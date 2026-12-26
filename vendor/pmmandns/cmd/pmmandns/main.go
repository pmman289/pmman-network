package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"log"
	"net"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/miekg/dns"
	"pmmandns/internal/cache"
	"pmmandns/internal/config"
	"pmmandns/internal/rules"
	"pmmandns/internal/server"
	"pmmandns/internal/upstream"
)

func main() {
	path := flag.String("config", "/etc/pmmandns/config.json", "configuration file")
	check := flag.Bool("check", false, "validate the configuration and rule files, then exit")
	ready := flag.String("ready-file", "", "notify the supervising node after all sockets are listening")
	flag.Parse()
	c, err := config.Load(*path)
	if err != nil {
		log.Fatal(err)
	}
	handler, err := newHandler(c)
	if err != nil {
		log.Fatal(err)
	}
	if *check {
		return
	}
	ctx, cancel := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer cancel()
	if err = serve(ctx, c.Listen, handler, *ready); err != nil {
		log.Fatal(err)
	}
}

func newHandler(c config.Config) (*server.Server, error) {
	def := rules.Foreign
	if c.DefaultGroup == "domestic" {
		def = rules.Domestic
	}
	if c.GeositeDomestic == "" {
		c.GeositeDomestic = "cn"
	}
	if c.GeositeForeign == "" {
		c.GeositeForeign = "geolocation-!cn"
	}
	matcher, err := rules.NewWithGeosite(c.GeositeFile, c.GeositeDomestic, c.GeositeForeign, c.DomesticRules, c.ForeignRules, def)
	if err != nil {
		return nil, err
	}
	timeout := time.Duration(c.TimeoutMS) * time.Millisecond
	handler := &server.Server{
		Matcher: matcher, Domestic: upstream.New(c.DomesticUpstreams, timeout), Foreign: upstream.New(c.ForeignUpstreams, timeout),
		Cache: cache.New(c.CacheSize), Timeout: timeout, MaxTTL: c.MaxTTL, NegativeTTL: c.NegativeTTL,
	}
	if c.LocalUpstream != "" {
		handler.Local = upstream.New([]string{c.LocalUpstream}, timeout)
		handler.LocalSuffixes = c.LocalSuffixes
	}
	if len(c.DN42Upstreams) > 0 {
		handler.DN42 = upstream.New(c.DN42Upstreams, timeout)
	}
	return handler, nil
}

// Bind the complete UDP/TCP set before serving. A process with only a subset
// of its listeners is not a ready DNS daemon.
func bind(addresses []string) ([]*dns.Server, error) {
	var servers []*dns.Server
	for _, addr := range addresses {
		family := "4"
		host, _, err := net.SplitHostPort(addr)
		if err != nil {
			closeListeners(servers)
			return nil, err
		}
		if ip := net.ParseIP(host); ip != nil && ip.To4() == nil {
			family = "6"
		}
		udp, err := net.ListenPacket("udp"+family, addr)
		if err != nil {
			closeListeners(servers)
			return nil, err
		}
		servers = append(servers, &dns.Server{PacketConn: udp, Net: "udp", Addr: addr, UDPSize: 1232})
		tcp, err := net.Listen("tcp"+family, addr)
		if err != nil {
			closeListeners(servers)
			return nil, err
		}
		servers = append(servers, &dns.Server{Listener: tcp, Net: "tcp", Addr: addr})
	}
	return servers, nil
}

func closeListeners(servers []*dns.Server) {
	for _, srv := range servers {
		if srv.PacketConn != nil {
			_ = srv.PacketConn.Close()
		}
		if srv.Listener != nil {
			_ = srv.Listener.Close()
		}
	}
}

func serve(ctx context.Context, addresses []string, handler *server.Server, ready string) (err error) {
	servers, err := bind(addresses)
	if err != nil {
		return fmt.Errorf("DNS listen failed: %w", err)
	}
	defer closeListeners(servers)
	started := make(chan struct{}, len(servers))
	stopped := make(chan error, len(servers))
	for _, srv := range servers {
		srv.Handler = handler
		srv.NotifyStartedFunc = func() { started <- struct{}{} }
		go func() { stopped <- srv.ActivateAndServe() }()
	}
	defer func() {
		deadline, cancel := context.WithTimeout(context.Background(), 6*time.Second)
		defer cancel()
		for _, srv := range servers {
			if shutdownErr := srv.ShutdownContext(deadline); shutdownErr != nil {
				err = errors.Join(err, shutdownErr)
			}
		}
	}()
	for range servers {
		select {
		case <-started:
		case fail := <-stopped:
			return fmt.Errorf("DNS startup failed: %v", fail)
		case <-ctx.Done():
			return nil
		}
	}
	if ready != "" {
		f, e := os.OpenFile(ready, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
		if e != nil {
			return e
		}
		defer os.Remove(ready)
		if err = f.Close(); err != nil {
			return err
		}
	}
	log.Printf("dns_ready listeners=%d", len(servers))
	ticker := time.NewTicker(5 * time.Minute)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return nil
		case fail := <-stopped:
			return fmt.Errorf("DNS listener stopped: %v", fail)
		case <-ticker.C:
			data, _ := json.Marshal(handler.Stats())
			log.Printf("dns_stats %s", data)
		}
	}
}
