package rules

import (
	"os"
	"path/filepath"
	"testing"

	"google.golang.org/protobuf/encoding/protowire"
)

func site(name string, typ uint64, value string) []byte {
	d := protowire.AppendVarint(protowire.AppendTag(nil, 1, protowire.VarintType), typ)
	d = protowire.AppendString(protowire.AppendTag(d, 2, protowire.BytesType), value)
	entry := protowire.AppendString(protowire.AppendTag(nil, 1, protowire.BytesType), name)
	entry = protowire.AppendBytes(protowire.AppendTag(entry, 2, protowire.BytesType), d)
	return protowire.AppendBytes(protowire.AppendTag(nil, 1, protowire.BytesType), entry)
}

func TestManualBeforeSitesAndMostSpecificMatch(t *testing.T) {
	dir := t.TempDir()
	save := func(name string, data []byte) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, data, 0600); err != nil {
			t.Fatal(err)
		}
		return path
	}
	sites := append(site("CN", 3, "outside.example"), site("-cn", 2, "example.org")...)
	sites = append(sites, site("extra", 0, "contains")...)
	sites = append(sites, site("extra", 1, "^shop[0-9]+[.]example$")...)
	m, err := NewWithGeosite(save("sites", sites), "cn; EXTRA", "-cn", []string{save("a", []byte("example.org\ntest\n"))}, []string{save("b", []byte("outside.example\nspecific.test\n"))}, Foreign)
	if err != nil {
		t.Fatal(err)
	}
	for name, want := range map[string]Group{
		"outside.example": Foreign, "_service._tcp.example.org.": Domestic,
		"domain-contains.io": Domestic, "shop42.example.": Domestic, "shop.example": Foreign,
		"www.specific.test": Foreign, "a.test": Domestic,
	} {
		if got := m.Match(name); got != want {
			t.Errorf("%s: got %v, want %v", name, got, want)
		}
	}
}

func TestInvalidSelectedPatternRejected(t *testing.T) {
	path := filepath.Join(t.TempDir(), "invalid.dat")
	if err := os.WriteFile(path, site("cn", 1, "("), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := NewWithGeosite(path, "cn", "", nil, nil, Foreign); err == nil {
		t.Fatal("invalid expression accepted")
	}
}

func TestGeoSiteSelectorsRespectCaseInsensitiveAttributes(t *testing.T) {
	var file []byte
	for _, item := range [][2]string{{"example.test", "CN"}, {"not-selected.test", "other"}, {"empty.test", ""}} {
		d := protowire.AppendVarint(protowire.AppendTag(nil, 1, protowire.VarintType), 2)
		d = protowire.AppendString(protowire.AppendTag(d, 2, protowire.BytesType), item[0])
		if item[1] != "" {
			attr := protowire.AppendString(protowire.AppendTag(nil, 1, protowire.BytesType), item[1])
			d = protowire.AppendBytes(protowire.AppendTag(d, 3, protowire.BytesType), attr)
		}
		entry := protowire.AppendString(protowire.AppendTag(nil, 1, protowire.BytesType), "VENDOR")
		entry = protowire.AppendBytes(protowire.AppendTag(entry, 2, protowire.BytesType), d)
		file = protowire.AppendBytes(protowire.AppendTag(file, 1, protowire.BytesType), entry)
	}
	path := filepath.Join(t.TempDir(), "rules.dat")
	if err := os.WriteFile(path, file, 0600); err != nil {
		t.Fatal(err)
	}
	m, err := NewWithGeosite(path, "vendor@cn", "", nil, nil, Foreign)
	if err != nil {
		t.Fatal(err)
	}
	if m.Match("www.example.test") != Domestic || m.Match("not-selected.test") != Foreign || m.Match("empty.test") != Foreign {
		t.Fatal("attribute did not constrain the category")
	}
	all, err := NewWithGeosite(path, "vendor", "", nil, nil, Foreign)
	if err != nil || all.Match("empty.test") != Domestic {
		t.Fatal("bare category not retained")
	}
}
