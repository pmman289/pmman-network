// Package upstream implements ordered, deadline-bounded DNS failover inside
// one routing group. A valid negative answer is authoritative for the query.
package upstream

import (
	"context"
	"errors"
	"strings"
	"time"

	"github.com/miekg/dns"
)

type Resolver struct {
	servers []string
	timeout time.Duration
}

func New(servers []string, timeout time.Duration) *Resolver {
	return &Resolver{servers: append([]string(nil), servers...), timeout: timeout}
}

func (r *Resolver) Exchange(ctx context.Context, req *dns.Msg) (*dns.Msg, error) {
	if req == nil || len(req.Question) != 1 {
		return nil, errors.New("invalid DNS question")
	}
	last := errors.New("no upstream servers")
	for i, server := range r.servers {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		// Reserve time for later servers even if the first one never replies.
		budget := r.timeout
		if end, ok := ctx.Deadline(); ok {
			budget = min(budget, time.Until(end)/time.Duration(len(r.servers)-i))
		}
		attempt, cancel := context.WithTimeout(ctx, budget)
		response, err := exchange(attempt, req, server, budget)
		cancel()
		if err == nil {
			return response, nil
		}
		last = err
	}
	return nil, last
}

func exchange(ctx context.Context, req *dns.Msg, server string, timeout time.Duration) (*dns.Msg, error) {
	c := &dns.Client{Net: "udp", Timeout: timeout, UDPSize: 1232}
	request := req.Copy()
	request.Id = dns.Id()
	response, _, err := c.ExchangeContext(ctx, request, server)
	if err == nil && response.Truncated {
		c.Net = "tcp"
		response, _, err = c.ExchangeContext(ctx, request, server)
	}
	if err != nil {
		return nil, err
	}
	if !response.Response || response.Truncated || response.Opcode != request.Opcode ||
		response.Id != request.Id || len(response.Question) != 1 ||
		!sameQuestion(request.Question[0], response.Question[0]) {
		return nil, errors.New("unexpected upstream DNS response")
	}
	response.Id = req.Id
	return response, nil
}

func sameQuestion(a, b dns.Question) bool {
	return strings.EqualFold(a.Name, b.Name) && a.Qtype == b.Qtype && a.Qclass == b.Qclass
}
