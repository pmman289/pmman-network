package rules

import (
	"fmt"
	"io"
	"os"
	"regexp"
	"strings"

	"google.golang.org/protobuf/encoding/protowire"
)

const maxGeositeSize = 32 << 20

func categories(raw string) map[string]bool {
	result := make(map[string]bool)
	for _, part := range strings.FieldsFunc(raw, func(r rune) bool { return r == ',' || r == ';' || r == '\n' }) {
		if name := strings.ToLower(strings.TrimSpace(part)); name != "" {
			result[name] = true
		}
	}
	return result
}

// Only compile the selected GeoSite categories. Avoid copying each unrelated
// domain: slices into the file are retained only while parsing its entry.
func loadGeosite(path, domesticName, foreignName string, domestic, foreign *domainTrie) error {
	file, err := os.Open(path)
	if err != nil {
		return err
	}
	defer file.Close()
	b, err := io.ReadAll(io.LimitReader(file, maxGeositeSize+1))
	if err != nil {
		return err
	}
	if len(b) == 0 || len(b) > maxGeositeSize {
		return fmt.Errorf("invalid geosite size")
	}
	wantDomestic, wantForeign := categories(domesticName), categories(foreignName)
	for len(b) > 0 {
		num, typ, n := protowire.ConsumeTag(b)
		if n < 0 {
			return fmt.Errorf("geosite: invalid list tag: %v", protowire.ParseError(n))
		}
		b = b[n:]
		if num == 1 && typ == protowire.BytesType {
			entry, used := protowire.ConsumeBytes(b)
			if used < 0 {
				return fmt.Errorf("geosite: invalid site entry: %v", protowire.ParseError(used))
			}
			if err := loadGeoSiteEntry(entry, domestic, foreign, wantDomestic, wantForeign); err != nil {
				return err
			}
			b = b[used:]
			continue
		}
		used := protowire.ConsumeFieldValue(num, typ, b)
		if used < 0 {
			return fmt.Errorf("geosite: invalid field: %v", protowire.ParseError(used))
		}
		b = b[used:]
	}
	return nil
}

func loadGeoSiteEntry(b []byte, domestic, foreign *domainTrie, wantDomestic, wantForeign map[string]bool) error {
	var name string
	var domains [][]byte
	for len(b) > 0 {
		num, typ, n := protowire.ConsumeTag(b)
		if n < 0 {
			return fmt.Errorf("geosite: invalid site tag: %v", protowire.ParseError(n))
		}
		b = b[n:]
		switch {
		case num == 1 && typ == protowire.BytesType:
			v, used := protowire.ConsumeBytes(b)
			if used < 0 {
				return fmt.Errorf("geosite: invalid country code: %v", protowire.ParseError(used))
			}
			name = string(v)
			b = b[used:]
		case num == 2 && typ == protowire.BytesType:
			v, used := protowire.ConsumeBytes(b)
			if used < 0 {
				return fmt.Errorf("geosite: invalid domain: %v", protowire.ParseError(used))
			}
			domains = append(domains, v)
			b = b[used:]
		default:
			used := protowire.ConsumeFieldValue(num, typ, b)
			if used < 0 {
				return fmt.Errorf("geosite: invalid site field: %v", protowire.ParseError(used))
			}
			b = b[used:]
		}
	}

	toDomestic := wantDomestic[strings.ToLower(name)]
	toForeign := wantForeign[strings.ToLower(name)]
	if !toDomestic && !toForeign {
		return nil
	}
	for _, raw := range domains {
		typ, value, ok, err := parseGeoSiteDomain(raw)
		if err != nil {
			return err
		}
		if !ok {
			continue
		}
		for _, dst := range []*domainTrie{domestic, foreign} {
			if (dst == domestic && !toDomestic) || (dst == foreign && !toForeign) {
				continue
			}
			switch typ {
			case 0:
				word := strings.ToLower(strings.Trim(strings.TrimSpace(value), "."))
				if word != "" {
					dst.keywords = append(dst.keywords, word)
				}
			case 1:
				re, err := regexp.Compile(value)
				if err != nil {
					return fmt.Errorf("invalid geosite regular expression in category %q", name)
				}
				dst.patterns = append(dst.patterns, re)
			case 2, 3:
				if domain, err := normalize(value); err == nil {
					dst.add(domain, typ == 2, typ == 3)
				}
			default:
				return fmt.Errorf("unsupported geosite rule type %d", typ)
			}
		}
	}
	return nil
}

func parseGeoSiteDomain(b []byte) (typ int, value string, ok bool, err error) {
	var typeValue uint64
	for len(b) > 0 {
		num, wire, n := protowire.ConsumeTag(b)
		if n < 0 {
			return 0, "", false, protowire.ParseError(n)
		}
		b = b[n:]
		switch {
		case num == 1 && wire == protowire.VarintType:
			v, used := protowire.ConsumeVarint(b)
			if used < 0 {
				return 0, "", false, protowire.ParseError(used)
			}
			typeValue = v
			b = b[used:]
		case num == 2 && wire == protowire.BytesType:
			v, used := protowire.ConsumeBytes(b)
			if used < 0 {
				return 0, "", false, protowire.ParseError(used)
			}
			value = string(v)
			b = b[used:]
		default:
			used := protowire.ConsumeFieldValue(num, wire, b)
			if used < 0 {
				return 0, "", false, protowire.ParseError(used)
			}
			b = b[used:]
		}
	}
	return int(typeValue), value, value != "", nil
}
