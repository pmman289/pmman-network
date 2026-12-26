package server

import (
	"context"

	"github.com/miekg/dns"
	"pmmandns/internal/cache"
)

// A single decision covers both address families. Non-address questions (MX,
// TXT, HTTPS, etc.) are forwarded unmodified to the domestic resolver.
func (s *Server) queryDomestic(ctx context.Context, req *dns.Msg) cache.Answer {
	ask := func(typ uint16) *dns.Msg {
		r := req.Copy()
		r.Question[0].Qtype = typ
		m, err := s.Domestic.Exchange(ctx, r)
		if err != nil || (m.Rcode != dns.RcodeSuccess && m.Rcode != dns.RcodeNameError) {
			return nil
		}
		return m
	}
	ch := make(chan *dns.Msg, 1)
	go func() { ch <- ask(dns.TypeAAAA) }()
	a := ask(dns.TypeA)
	aaaa := <-ch
	partial := a == nil || aaaa == nil
	if a == nil && aaaa == nil {
		return cache.Answer{}
	}
	for _, candidate := range []struct {
		message *dns.Msg
		typ     uint16
	}{{a, dns.TypeA}, {aaaa, dns.TypeAAAA}} {
		m := candidate.message
		if m == nil || m.Rcode != dns.RcodeSuccess {
			continue
		}
		var selected []dns.RR
		found := false
		for _, rr := range m.Answer {
			switch rr.Header().Rrtype {
			case candidate.typ:
				found = true
				selected = append(selected, rr)
			case dns.TypeCNAME:
				selected = append(selected, rr)
			}
		}
		if !found {
			continue
		}
		// A fresh A record can change an AAAA-only decision. Do not retain
		// that result beyond the lifetime of the negative A response.
		if candidate.typ == dns.TypeAAAA && a != nil {
			cache.LimitTTL(m, cache.TTL(a, s.MaxTTL, s.NegativeTTL))
		}
		if len(selected) != len(m.Answer) {
			m.AuthenticatedData = false
			m.Answer = selected
		}
		return cache.Answer{Message: m, Family: candidate.typ, Partial: partial}
	}
	// The key is shared by A and AAAA, including concurrent misses. The
	// leader's question must never decide a follower's failure or denial.
	if a == nil {
		return cache.Answer{Message: aaaa, Family: dns.TypeAAAA, Partial: true}
	}
	if aaaa == nil {
		return cache.Answer{Message: a, Family: dns.TypeA, Partial: true}
	}
	return cache.Answer{
		Message:      a,
		NegativeAAAA: aaaa,
		Partial:      a.Rcode != aaaa.Rcode || len(a.Answer) != 0 || len(aaaa.Answer) != 0,
	}
}
