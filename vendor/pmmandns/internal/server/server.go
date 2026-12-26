// Package server classifies requests before looking up any cached data.
// Domestic address preference never changes the upstream group for a name.
package server

import (
	"context"
	"fmt"
	"net"
	"strings"
	"sync/atomic"
	"time"

	"github.com/miekg/dns"
	"golang.org/x/sync/singleflight"
	"pmmandns/internal/cache"
	"pmmandns/internal/rules"
	"pmmandns/internal/upstream"
)

const maxInflight = 256

type Server struct {
	Matcher                                                 *rules.Matcher
	Domestic, Foreign, Local                                *upstream.Resolver
	DN42                                                    *upstream.Resolver
	Cache                                                   *cache.Cache
	Timeout                                                 time.Duration
	MaxTTL, NegativeTTL                                     uint32
	LocalSuffixes                                           []string
	pending                                                 singleflight.Group
	active                                                  atomic.Int32
	queries, hits, failures, rejected, partial, writeErrors atomic.Uint64
}

// Stats reports aggregate counters without names, client addresses or payloads.
func (s *Server) Stats() map[string]uint64 {
	return map[string]uint64{"queries": s.queries.Load(), "hits": s.hits.Load(), "failures": s.failures.Load(),
		"rejected": s.rejected.Load(), "partial": s.partial.Load(), "writeErrors": s.writeErrors.Load()}
}

func (s *Server) ServeDNS(w dns.ResponseWriter, req *dns.Msg) {
	s.queries.Add(1)
	if len(req.Question) != 1 || req.Response || req.Opcode != dns.OpcodeQuery {
		s.write(w, req, new(dns.Msg).SetRcode(req, dns.RcodeFormatError))
		return
	}
	if s.active.Add(1) > maxInflight {
		s.active.Add(-1)
		s.rejected.Add(1)
		s.write(w, req, new(dns.Msg).SetRcode(req, dns.RcodeServerFailure))
		return
	}
	defer s.active.Add(-1)
	q := req.Question[0]
	name := strings.TrimSuffix(strings.ToLower(q.Name), ".")
	result := s.resolve(req, name)
	if result.Partial {
		s.partial.Add(1)
	}
	if result.Message == nil || (result.Partial && result.Family != 0 && result.Family != q.Qtype) {
		s.failures.Add(1)
		s.write(w, req, new(dns.Msg).SetRcode(req, dns.RcodeServerFailure))
		return
	}
	// The singleflight value is shared. Never edit its message or RR slices.
	response := result.Message
	if q.Qtype == dns.TypeAAAA && result.NegativeAAAA != nil {
		response = result.NegativeAAAA
	}
	m := response.Copy()
	m.Id = req.Id
	m.Question[0] = q
	if result.Family != 0 && q.Qtype != result.Family {
		m = new(dns.Msg).SetReply(req)
		m.RecursionAvailable = response.RecursionAvailable
	}
	s.write(w, req, m)
}

func (s *Server) write(w dns.ResponseWriter, req, m *dns.Msg) {
	if _, udp := w.LocalAddr().(*net.UDPAddr); udp {
		size := dns.MinMsgSize
		if opt := req.IsEdns0(); opt != nil {
			size = max(size, min(int(opt.UDPSize()), 1232))
		}
		m.Truncate(size)
	}
	if err := w.WriteMsg(m); err != nil {
		s.writeErrors.Add(1)
	}
}

func (s *Server) resolve(req *dns.Msg, name string) cache.Answer {
	q := req.Question[0]
	resolver := s.Foreign
	domestic, private := false, false
	switch {
	case s.DN42 != nil && isDN42(name):
		resolver, private = s.DN42, true
	case s.Local != nil && matchesLocalSuffix(name, s.LocalSuffixes):
		resolver, private = s.Local, true
	case s.Matcher.Match(name) == rules.Domestic:
		resolver = s.Domestic
		domestic = q.Qtype == dns.TypeA || q.Qtype == dns.TypeAAAA
	}
	lookup := func() cache.Answer {
		ctx, cancel := context.WithTimeout(context.Background(), s.Timeout)
		defer cancel()
		if domestic {
			return s.queryDomestic(ctx, req)
		}
		m, err := resolver.Exchange(ctx, req)
		if err != nil {
			return cache.Answer{}
		}
		return cache.Answer{Message: m}
	}
	// Options can contain cookies or client subnets. Neither those nor local
	// answers may cross clients. Simple EDNS requests share only exact flags.
	key, ok := cacheKey(req, name, domestic)
	if private || !ok {
		return lookup()
	}
	if v, ok := s.Cache.Get(key); ok {
		s.hits.Add(1)
		return v
	}
	v, _, _ := s.pending.Do(key, func() (any, error) {
		if v, ok := s.Cache.Get(key); ok {
			s.hits.Add(1)
			return v, nil
		}
		result := lookup()
		ttl := cache.TTL(result.Message, s.MaxTTL, s.NegativeTTL)
		if other := result.NegativeAAAA; other != nil {
			ttl = min(ttl, cache.TTL(other, s.MaxTTL, s.NegativeTTL))
		}
		if result.Message != nil && !result.Partial {
			if ttl > 0 {
				result.LimitTTL(ttl)
				s.Cache.Put(key, result, ttl)
			} else if result.NegativeAAAA != nil {
				result.LimitTTL(0)
			} else if result.Message.Rcode == dns.RcodeSuccess {
				result.LimitTTL(s.MaxTTL)
			}
		}
		return result, nil
	})
	return v.(cache.Answer)
}

func cacheKey(req *dns.Msg, name string, joint bool) (string, bool) {
	q := req.Question[0]
	opt := req.IsEdns0()
	var flags uint32
	var size uint16
	if len(req.Answer) > 0 || len(req.Ns) > 0 || len(req.Extra) > 1 {
		return "", false
	}
	if len(req.Extra) == 1 {
		if opt == nil || len(opt.Option) > 0 || opt.Version() != 0 {
			return "", false
		}
		flags = opt.Hdr.Ttl
		size = opt.UDPSize()
	}
	typ := q.Qtype
	if joint {
		typ = dns.TypeA
	}
	return fmt.Sprintf("%d/%d/%t/%t/%t/%d/%d/%s", typ, q.Qclass, req.RecursionDesired, req.CheckingDisabled, req.AuthenticatedData, flags, size, name), true
}

func isDN42(name string) bool { return name == "dn42" || strings.HasSuffix(name, ".dn42") }

func matchesLocalSuffix(name string, suffixes []string) bool {
	for _, suffix := range suffixes {
		suffix = strings.TrimSuffix(strings.ToLower(strings.TrimSpace(suffix)), ".")
		if suffix != "" && (name == suffix || strings.HasSuffix(name, "."+suffix)) {
			return true
		}
	}
	return false
}
