package upstream

import (
	"context"
	"errors"
	"net"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/miekg/dns"
)

func listener(t *testing.T, handler dns.HandlerFunc) string {
	t.Helper()
	// TCP and UDP use separate ephemeral allocators. Keep both bound
	// before publishing the address and retry only a bind collision.
	var pc net.PacketConn
	var ln net.Listener
	var addr string
	var err error
	for range 12 {
		ln, err = net.Listen("tcp4", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		addr = ln.Addr().String()
		pc, err = net.ListenPacket("udp4", addr)
		if err == nil {
			break
		}
		ln.Close()
		if !errors.Is(err, syscall.EADDRINUSE) {
			t.Fatal(err)
		}
	}
	if err != nil {
		t.Fatal(err)
	}
	for _, srv := range []*dns.Server{{PacketConn: pc, Net: "udp"}, {Listener: ln, Net: "tcp"}} {
		ready := make(chan struct{})
		srv.NotifyStartedFunc = func() { close(ready) }
		srv.Handler = handler
		go srv.ActivateAndServe()
		<-ready
		t.Cleanup(func() { _ = srv.Shutdown() })
	}
	return addr
}

func TestTimeoutReservesBudgetAndTruncationUsesTCP(t *testing.T) {
	silent := listener(t, func(dns.ResponseWriter, *dns.Msg) {})
	var tcp atomic.Bool
	fallback := listener(t, func(w dns.ResponseWriter, r *dns.Msg) {
		m := new(dns.Msg).SetReply(r)
		if _, ok := w.LocalAddr().(*net.TCPAddr); ok {
			tcp.Store(true)
			m.Rcode = dns.RcodeNameError
		} else {
			m.Truncated = true
		}
		_ = w.WriteMsg(m)
	})
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	req := new(dns.Msg).SetQuestion("example.test.", dns.TypeA)
	response, err := New([]string{silent, fallback}, time.Second).Exchange(ctx, req)
	if err != nil || !tcp.Load() || response.Id != req.Id || response.Rcode != dns.RcodeNameError {
		t.Fatalf("TCP failover: %v, %v", response, err)
	}
}

func TestMismatchedQuestionRejected(t *testing.T) {
	addr := listener(t, func(w dns.ResponseWriter, r *dns.Msg) {
		m := new(dns.Msg).SetReply(r)
		m.Question[0].Name = "other.test."
		_ = w.WriteMsg(m)
	})
	resolver := New([]string{addr}, 200*time.Millisecond)
	if _, err := resolver.Exchange(context.Background(), new(dns.Msg).SetQuestion("example.test.", dns.TypeA)); err == nil {
		t.Fatal("accepted unrelated answer")
	}
}
