package config

import (
	"encoding/json"
	"fmt"
	"net"
	"net/netip"
	"os"
	"strconv"
	"strings"
)

type Config struct {
	Listen            []string `json:"listen"`
	DomesticUpstreams []string `json:"domestic_upstreams"`
	ForeignUpstreams  []string `json:"foreign_upstreams"`
	DomesticRules     []string `json:"domestic_rules"`
	ForeignRules      []string `json:"foreign_rules"`
	GeositeFile       string   `json:"geosite_file"`
	GeositeDomestic   string   `json:"geosite_domestic"`
	GeositeForeign    string   `json:"geosite_foreign"`
	DefaultGroup      string   `json:"default_group"`
	TimeoutMS         int      `json:"timeout_ms"`
	CacheSize         int      `json:"cache_size"`
	MaxTTL            uint32   `json:"max_ttl"`
	NegativeTTL       uint32   `json:"negative_ttl"`
	LocalUpstream     string   `json:"local_upstream"`
	LocalSuffixes     []string `json:"local_suffixes"`
	DN42Upstreams     []string `json:"dn42_upstreams"`
}

func Load(path string) (Config, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return Config{}, err
	}
	c := Config{DefaultGroup: "foreign", TimeoutMS: 1200, CacheSize: 4096, MaxTTL: 86400, NegativeTTL: 30}
	if err := json.Unmarshal(b, &c); err != nil {
		return Config{}, err
	}
	if len(c.Listen) == 0 || len(c.DomesticUpstreams) == 0 || len(c.ForeignUpstreams) == 0 {
		return Config{}, fmt.Errorf("listen and both upstream groups are required")
	}
	if c.DefaultGroup != "domestic" && c.DefaultGroup != "foreign" {
		return Config{}, fmt.Errorf("default_group must be domestic or foreign")
	}
	if c.TimeoutMS < 200 || c.TimeoutMS > 5000 || c.CacheSize < 1 || c.CacheSize > 65536 || c.MaxTTL == 0 || c.NegativeTTL == 0 {
		return Config{}, fmt.Errorf("invalid timeout_ms, cache_size, max_ttl or negative_ttl")
	}
	listeners := make(map[string]struct{})
	for i, addr := range c.Listen {
		endpoint, err := netip.ParseAddrPort(strings.TrimSpace(addr))
		if err != nil || endpoint.Port() == 0 || endpoint.Addr().IsMulticast() {
			return Config{}, fmt.Errorf("invalid listen address at index %d", i)
		}
		c.Listen[i] = endpoint.String()
		if _, ok := listeners[c.Listen[i]]; ok {
			return Config{}, fmt.Errorf("duplicate listen address")
		}
		listeners[c.Listen[i]] = struct{}{}
	}
	normalize := func(servers []string) error {
		for i, s := range servers {
			endpoint, err := normalizeUpstream(s)
			if err != nil {
				return err
			}
			if _, loop := listeners[endpoint]; loop {
				return fmt.Errorf("upstream points to a local listener")
			}
			servers[i] = endpoint
		}
		return nil
	}
	for _, group := range [][]string{c.DomesticUpstreams, c.ForeignUpstreams, c.DN42Upstreams} {
		if err := normalize(group); err != nil {
			return Config{}, err
		}
	}
	if c.LocalUpstream != "" {
		local := []string{c.LocalUpstream}
		if err := normalize(local); err != nil {
			return Config{}, err
		}
		c.LocalUpstream = local[0]
	}
	return c, nil
}

func normalizeUpstream(value string) (string, error) {
	value = strings.TrimSpace(value)
	if ip, err := netip.ParseAddr(value); err == nil {
		value = net.JoinHostPort(ip.String(), "53")
	}
	host, port, err := net.SplitHostPort(value)
	if err != nil {
		return "", fmt.Errorf("invalid upstream address")
	}
	number, err := strconv.ParseUint(port, 10, 16)
	if err != nil || number == 0 {
		return "", fmt.Errorf("invalid upstream port")
	}
	ip, err := netip.ParseAddr(host)
	if err != nil || ip.IsUnspecified() || ip.IsMulticast() {
		return "", fmt.Errorf("invalid upstream IP")
	}
	return netip.AddrPortFrom(ip.Unmap(), uint16(number)).String(), nil
}
