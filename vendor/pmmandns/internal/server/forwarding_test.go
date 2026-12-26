package server

import (
	"net"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/miekg/dns"
	"pmmandns/internal/rules"
	"pmmandns/internal/upstream"
)

func responder(t *testing.T, reply func(*dns.Msg)) *net.UDPAddr {
	t.Helper()
	socket, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	ready := make(chan struct{})
	srv := &dns.Server{PacketConn: socket, Net: "udp", NotifyStartedFunc: func() { close(ready) }, Handler: dns.HandlerFunc(func(w dns.ResponseWriter, r *dns.Msg) {
		m := new(dns.Msg).SetReply(r)
		reply(m)
		_ = w.WriteMsg(m)
	})}
	go srv.ActivateAndServe()
	<-ready
	t.Cleanup(func() { _ = srv.Shutdown() })
	return socket.LocalAddr().(*net.UDPAddr)
}

func TestDomesticNonAddressAndPartialResults(t *testing.T) {
	var reqs atomic.Int32
	addr := responder(t, func(m *dns.Msg) {
		reqs.Add(1)
		q := m.Question[0]
		h := dns.RR_Header{Name: q.Name, Rrtype: q.Qtype, Class: q.Qclass, Ttl: 45}
		switch q.Qtype {
		case dns.TypeA:
			m.Rcode = dns.RcodeServerFailure
		case dns.TypeAAAA:
			m.Answer = []dns.RR{&dns.AAAA{Hdr: h, AAAA: net.ParseIP("2001:db8::2")}}
		case dns.TypeTXT:
			m.Answer = []dns.RR{&dns.TXT{Hdr: h, Txt: []string{"text"}}}
		}
	})
	s := newTestServer(t, addr.String())
	if m := query(t, s, dns.TypeTXT); len(m.Answer) != 1 || reqs.Load() != 1 {
		t.Fatal("TXT was replaced by address lookup")
	}
	for range 2 {
		if m := query(t, s, dns.TypeAAAA); len(m.Answer) != 1 || m.Rcode != dns.RcodeSuccess {
			t.Fatalf("partial response: %v", m)
		}
	}
	if reqs.Load() != 5 || s.Stats()["partial"] != 2 {
		t.Fatal("unexpected partial result reuse")
	}
}

func TestDomesticFailedFamilyCannotBorrowANegativeOrPositiveAnswer(t *testing.T) {
	for _, failed := range []uint16{dns.TypeA, dns.TypeAAAA} {
		for _, positive := range []bool{false, true} {
			addr := responder(t, func(m *dns.Msg) {
				q := m.Question[0]
				h := dns.RR_Header{Name: q.Name, Rrtype: q.Qtype, Class: q.Qclass, Ttl: 60}
				switch {
				case q.Qtype == failed:
					m.Rcode = dns.RcodeServerFailure
				case !positive:
					m.Rcode = dns.RcodeSuccess
				case q.Qtype == dns.TypeA:
					m.Answer = []dns.RR{&dns.A{Hdr: h, A: net.ParseIP("192.0.2.3")}}
				default:
					m.Answer = []dns.RR{&dns.AAAA{Hdr: h, AAAA: net.ParseIP("2001:db8::3")}}
				}
			})
			s := newTestServer(t, addr.String())
			if m := query(t, s, failed); m.Rcode != dns.RcodeServerFailure || len(m.Answer) != 0 {
				t.Fatalf("%s upstream failure returned as a valid answer: %v", dns.TypeToString[failed], m)
			}
			other := uint16(dns.TypeAAAA)
			if failed == other {
				other = dns.TypeA
			}
			if m := query(t, s, other); m.Rcode != dns.RcodeSuccess || (len(m.Answer) != 0) != positive {
				t.Fatalf("lost valid %s result: %v", dns.TypeToString[other], m)
			}
		}
	}
}

func TestJointDenialsPreservePerFamilySOAAndRespectShorterTTL(t *testing.T) {
	for _, lifetime := range []uint32{0, 2} {
		var calls atomic.Int32
		addr := responder(t, func(m *dns.Msg) {
			calls.Add(1)
			q := m.Question[0]
			ttl := uint32(60)
			if q.Qtype == dns.TypeAAAA {
				ttl = lifetime
			}
			m.Ns = []dns.RR{&dns.SOA{
				Hdr: dns.RR_Header{Name: q.Name, Rrtype: dns.TypeSOA, Class: q.Qclass, Ttl: 60},
				Ns:  "ns.example.test.", Mbox: "mail.example.test.", Serial: uint32(q.Qtype), Minttl: ttl,
			}}
		})
		s := newTestServer(t, addr.String())
		for _, typ := range []uint16{dns.TypeA, dns.TypeAAAA} {
			m := query(t, s, typ)
			if len(m.Ns) != 1 || m.Ns[0].(*dns.SOA).Serial != uint32(typ) || m.Ns[0].Header().Ttl > lifetime {
				t.Fatalf("wrong denial for %s: %v", dns.TypeToString[typ], m)
			}
		}
		if (lifetime == 0 && calls.Load() != 4) || (lifetime != 0 && calls.Load() != 2) {
			t.Fatalf("unexpected reuse of joint denial with TTL %d (%d calls)", lifetime, calls.Load())
		}
	}
}

func TestForeignDoesNotCacheFailuresAndRebindsQuestion(t *testing.T) {
	var calls atomic.Int32
	addr := responder(t, func(m *dns.Msg) {
		if calls.Add(1) == 1 {
			m.Rcode = dns.RcodeServerFailure
			return
		}
		m.Answer = []dns.RR{&dns.A{Hdr: dns.RR_Header{Name: m.Question[0].Name, Rrtype: dns.TypeA, Class: dns.ClassINET, Ttl: 3600}, A: net.ParseIP("192.0.2.3")}}
	})
	s := newTestServer(t, addr.String())
	s.Matcher, _ = rules.New(nil, nil, rules.Foreign)
	if m := query(t, s, dns.TypeA); m.Rcode != dns.RcodeServerFailure {
		t.Fatal("did not forward failed response")
	}
	if m := query(t, s, dns.TypeA); len(m.Answer) != 1 || m.Answer[0].Header().Ttl != s.MaxTTL {
		t.Fatal("did not clamp the fresh result")
	}
	req := new(dns.Msg).SetQuestion("ExAmPlE.Com.", dns.TypeA)
	req.Id = 42
	w := &captureWriter{local: &net.UDPAddr{}}
	s.ServeDNS(w, req)
	if w.msg.Id != 42 || w.msg.Question[0].Name != req.Question[0].Name || calls.Load() != 2 {
		t.Fatalf("cache rebound incorrectly: %v", w.msg)
	}
	req.SetEdns0(1232, false)
	req.IsEdns0().Option = append(req.IsEdns0().Option, &dns.EDNS0_COOKIE{Code: dns.EDNS0COOKIE, Cookie: "0102030405060708"})
	s.ServeDNS(w, req)
	s.ServeDNS(w, req)
	if calls.Load() != 4 {
		t.Fatal("cookie-bearing messages shared a cache entry")
	}
}

func TestColdMissesCoalesceWithoutSharingMutableResults(t *testing.T) {
	var calls atomic.Int32
	addr := responder(t, func(m *dns.Msg) {
		calls.Add(1)
		time.Sleep(20 * time.Millisecond)
		if q := m.Question[0]; q.Qtype == dns.TypeA {
			m.Answer = []dns.RR{&dns.A{Hdr: dns.RR_Header{Name: q.Name, Rrtype: q.Qtype, Class: q.Qclass, Ttl: 100}, A: net.ParseIP("192.0.2.9")}}
		}
	})
	s := newTestServer(t, addr.String())
	var group sync.WaitGroup
	for i := range 32 {
		group.Add(1)
		go func() {
			defer group.Done()
			typ := uint16(dns.TypeA)
			if i%2 != 0 {
				typ = dns.TypeAAAA
			}
			r := new(dns.Msg).SetQuestion("same.example.", typ)
			r.Id = uint16(i)
			w := &captureWriter{local: &net.UDPAddr{}}
			s.ServeDNS(w, r)
			if w.msg.Id != r.Id || w.msg.Question[0] != r.Question[0] || len(w.msg.Answer) != 1-(i%2) {
				t.Errorf("incorrect request identity %d", i)
			}
		}()
	}
	group.Wait()
	if calls.Load() != 2 {
		t.Fatalf("expected one A and AAAA, got %d upstream requests", calls.Load())
	}
}

func TestTruncatedUDPAndCompleteTCP(t *testing.T) {
	msg := new(dns.Msg).SetQuestion("large.example.", dns.TypeTXT)
	addr := responder(t, func(m *dns.Msg) {
		for range 8 {
			m.Answer = append(m.Answer, &dns.TXT{Hdr: dns.RR_Header{Name: "large.example.", Rrtype: dns.TypeTXT, Class: dns.ClassINET, Ttl: 50}, Txt: []string{string(make([]byte, 96))}})
		}
	})
	s := newTestServer(t, addr.String())
	s.Domestic = upstream.New([]string{addr.String()}, time.Second)
	w := &captureWriter{local: &net.UDPAddr{}}
	s.ServeDNS(w, msg)
	if !w.msg.Truncated || w.msg.Len() > dns.MinMsgSize {
		t.Fatalf("invalid UDP response %d", w.msg.Len())
	}
	w.local = &net.TCPAddr{}
	s.ServeDNS(w, msg)
	if w.msg.Truncated || len(w.msg.Answer) != 8 {
		t.Fatal("cache truncated for TCP client")
	}
}
