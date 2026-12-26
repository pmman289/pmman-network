// Package cache stores immutable DNS responses. The least recently used key
// is evicted at capacity. One domestic entry contains the joint A/AAAA choice.
package cache

import (
	"container/list"
	"sync"
	"time"

	"github.com/miekg/dns"
)

// Answer carries one ordinary response or a joint domestic result. When both
// families have no address keep the AAAA denial separately; its SOA and proof
// of nonexistence need not be the same as those of the A response.
type Answer struct {
	Message      *dns.Msg
	NegativeAAAA *dns.Msg
	Family       uint16
	Partial      bool
}

func (a Answer) clone() Answer {
	a.Message = a.Message.Copy()
	if a.NegativeAAAA != nil {
		a.NegativeAAAA = a.NegativeAAAA.Copy()
	}
	return a
}

func (a Answer) LimitTTL(ttl uint32) {
	LimitTTL(a.Message, ttl)
	if a.NegativeAAAA != nil {
		LimitTTL(a.NegativeAAAA, ttl)
	}
}

type item struct {
	key     string
	result  Answer
	expires time.Time
}

type Cache struct {
	mu      sync.Mutex
	entries map[string]*list.Element
	order   list.List
	max     int
	now     func() time.Time
}

func New(max int) *Cache {
	return &Cache{entries: make(map[string]*list.Element), max: max, now: time.Now}
}

func (c *Cache) Get(key string) (Answer, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	e := c.entries[key]
	if e == nil {
		return Answer{}, false
	}
	v := e.Value.(item)
	remaining := v.expires.Sub(c.now())
	if remaining <= 0 {
		c.remove(e)
		return Answer{}, false
	}
	c.order.MoveToFront(e)
	result := v.result.clone()
	result.LimitTTL(uint32((remaining + time.Second - 1) / time.Second))
	return result, true
}

func (c *Cache) Put(key string, result Answer, ttl uint32) {
	if c.max <= 0 || result.Message == nil || result.Partial || ttl == 0 {
		return
	}
	result = result.clone()
	c.mu.Lock()
	defer c.mu.Unlock()
	if e := c.entries[key]; e != nil {
		c.remove(e)
	} else if c.order.Len() >= c.max {
		c.remove(c.order.Back())
	}
	c.entries[key] = c.order.PushFront(item{key, result, c.now().Add(time.Duration(ttl) * time.Second)})
}

func (c *Cache) remove(e *list.Element) {
	delete(c.entries, e.Value.(item).key)
	c.order.Remove(e)
}

// TTL applies the minimum lifetime of all replayed records, including CNAME
// chains. An OPT header carries EDNS flags in the TTL field. Never age it.
func TTL(m *dns.Msg, maxTTL, negativeTTL uint32) uint32 {
	if m == nil || m.Truncated || m.IsTsig() != nil ||
		(m.Rcode != dns.RcodeSuccess && m.Rcode != dns.RcodeNameError) {
		return 0
	}
	negative := len(m.Answer) == 0 || m.Rcode == dns.RcodeNameError
	ttl := maxTTL
	if negative {
		ttl = min(ttl, negativeTTL)
	}
	for _, records := range [][]dns.RR{m.Answer, m.Ns, m.Extra} {
		for _, rr := range records {
			if rr.Header().Rrtype == dns.TypeOPT {
				continue
			}
			ttl = min(ttl, rr.Header().Ttl)
			if soa, ok := rr.(*dns.SOA); ok && negative {
				ttl = min(ttl, soa.Minttl)
			}
		}
	}
	return ttl
}

func LimitTTL(m *dns.Msg, ttl uint32) {
	for _, records := range [][]dns.RR{m.Answer, m.Ns, m.Extra} {
		for _, rr := range records {
			if h := rr.Header(); h.Rrtype != dns.TypeOPT && h.Ttl > ttl {
				h.Ttl = ttl
			}
		}
	}
}
