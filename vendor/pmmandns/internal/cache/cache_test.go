package cache

import (
	"fmt"
	"testing"
	"time"

	"github.com/miekg/dns"
)

func message(ttl uint32) *dns.Msg {
	m := new(dns.Msg)
	m.SetQuestion("example.test.", dns.TypeA)
	m.Answer = []dns.RR{&dns.A{Hdr: dns.RR_Header{Name: "example.test.", Rrtype: dns.TypeA, Class: dns.ClassINET, Ttl: ttl}}}
	return m
}

func TestLifetimeAndIsolation(t *testing.T) {
	now := time.Unix(1, 0)
	c := New(2)
	c.now = func() time.Time { return now }
	m := message(60)
	m.SetEdns0(1232, true)
	c.Put("x", Answer{Message: m}, 10)
	m.Answer[0].Header().Ttl = 0
	a, ok := c.Get("x")
	if !ok || a.Message.Answer[0].Header().Ttl != 10 || !a.Message.IsEdns0().Do() {
		t.Fatal("insert alias or OPT corruption")
	}
	a.Message.Answer[0].Header().Ttl = 77
	now = now.Add(3 * time.Second)
	b, _ := c.Get("x")
	if b.Message.Answer[0].Header().Ttl != 7 {
		t.Fatalf("TTL did not age: %+v", b)
	}
	now = now.Add(7 * time.Second)
	if _, ok := c.Get("x"); ok {
		t.Fatal("expired entry returned")
	}
}

func TestCapacityUsesRecency(t *testing.T) {
	c := New(2)
	for _, k := range []string{"a", "b", "a", "c"} {
		c.Put(k, Answer{Message: message(20)}, 20)
	}
	if _, ok := c.Get("b"); ok {
		t.Fatal("oldest entry survived eviction")
	}
	if _, ok := c.Get("a"); !ok {
		t.Fatal("replacement evicted a live entry")
	}
	c.Put("d", Answer{Message: message(5)}, 5)
	if _, ok := c.Get("c"); ok {
		t.Fatal("read did not update recency")
	}
	c.Put("e", Answer{Message: message(1), Partial: true}, 1)
	if _, ok := c.Get("e"); ok {
		t.Fatal("cached partial result")
	}
}

func TestTTLRespectsCNAMEZeroOptSOAAndRcode(t *testing.T) {
	m := message(120)
	m.Answer = append(m.Answer, &dns.CNAME{Hdr: dns.RR_Header{Rrtype: dns.TypeCNAME, Ttl: 12}})
	m.SetEdns0(1232, false)
	if TTL(m, 500, 7) != 12 || TTL(m, 10, 7) != 10 {
		t.Fatal("CNAME or configured TTL ignored")
	}
	m.Answer[0].Header().Ttl = 0
	if TTL(m, 500, 7) != 0 {
		t.Fatal("zero TTL ignored")
	}
	m.Answer = nil
	m.Rcode = dns.RcodeNameError
	m.Ns = []dns.RR{&dns.SOA{Hdr: dns.RR_Header{Rrtype: dns.TypeSOA, Ttl: 360}, Minttl: 4}}
	if TTL(m, 500, 7) != 4 {
		t.Fatal("SOA minimum ignored")
	}
	m.Rcode = dns.RcodeServerFailure
	if TTL(m, 500, 7) != 0 {
		t.Fatal("cached transient error")
	}
}

func BenchmarkCachedLookups(b *testing.B) {
	c := New(4096)
	keys := make([]string, 128)
	for i := range keys {
		keys[i] = fmt.Sprint(i)
		c.Put(keys[i], Answer{Message: message(300)}, 300)
	}
	b.ReportAllocs()
	b.ResetTimer()
	b.RunParallel(func(pb *testing.PB) {
		i := 0
		for pb.Next() {
			if _, ok := c.Get(keys[i%len(keys)]); !ok {
				b.Fatal("miss")
			}
			i++
		}
	})
}
