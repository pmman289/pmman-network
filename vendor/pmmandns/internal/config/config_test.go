package config

import (
	"os"
	"path/filepath"
	"testing"
)

func TestUpstreamValidation(t *testing.T) {
	for input, want := range map[string]string{
		"192.0.2.1": "192.0.2.1:53", "2001:db8::1": "[2001:db8::1]:53", "[::1]:1053": "[::1]:1053",
	} {
		got, e := normalizeUpstream(input)
		if e != nil || got != want {
			t.Fatalf("%s gave %s %v", input, got, e)
		}
	}
	for _, bad := range []string{" ", "1.2.3.4:0", "[::1]:66000", "0.0.0.0", "224.0.0.4", "127.0.0.1:http"} {
		if _, err := normalizeUpstream(bad); err == nil {
			t.Fatalf("accepted %q", bad)
		}
	}
}

func TestSelfLoopAndDuplicateListeners(t *testing.T) {
	for _, json := range []string{
		"{\"listen\":[\"127.0.0.1:53\"],\"domestic_upstreams\":[\"127.0.0.1\"],\"foreign_upstreams\":[\"::1\"]}",
		"{\"listen\":[\"127.0.0.1:53\",\"127.0.0.1:53\"],\"domestic_upstreams\":[\"127.0.0.2\"],\"foreign_upstreams\":[\"::1\"]}",
	} {
		path := filepath.Join(t.TempDir(), "config.json")
		if e := os.WriteFile(path, []byte(json), 0600); e != nil {
			t.Fatal(e)
		}
		if _, e := Load(path); e == nil {
			t.Fatal("unsafe config accepted")
		}
	}
}
