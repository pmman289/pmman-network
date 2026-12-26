//! Origin validation shared by the Windows service and Linux node.
//! Credentials are sent only to this configured origin. Callers must also
//! disable redirects on requests containing a password or token.
use http::Uri;
use std::net::{IpAddr, Ipv6Addr};

pub fn validate_base(value: &str) -> Result<(), &'static str> {
    const INVALID: &str = "主控地址格式无效，请使用带主机名的 HTTPS 地址";
    if value.is_empty()
        || value.len() > 2048
        || value.contains(['\\', '?', '#'])
        || value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(INVALID);
    }
    let uri: Uri = value.parse().map_err(|_| INVALID)?;
    let authority = uri.authority().ok_or(INVALID)?;
    let host = authority.host();
    if host.is_empty()
        || authority.as_str().contains(['@', '%'])
        || authority.as_str().ends_with(':')
        || authority.port_u16() == Some(0)
        || (authority.as_str() != host && authority.port_u16().is_none())
    {
        return Err(INVALID);
    }
    if uri
        .path()
        .split('/')
        .any(|part| matches!(part, "." | "..") || part.contains('%'))
    {
        return Err("主控地址路径必须为规范的固定前缀");
    }
    let loopback = if let Some(host) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        host.parse::<Ipv6Addr>().map_err(|_| INVALID)?.is_loopback()
    } else if let Ok(ip) = host.parse::<IpAddr>() {
        ip.is_loopback()
    } else {
        if host.len() > 253
            || host.trim_end_matches('.').split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(INVALID);
        }
        host.eq_ignore_ascii_case("localhost")
    };
    match uri.scheme_str() {
        Some("https") => Ok(()),
        Some("http") if loopback => Ok(()),
        _ => Err("生产主控必须使用 HTTPS，HTTP 仅限本机回环地址开发使用"),
    }
}

/// Keep per-node return routes out of the OS built-in tables. iproute2
/// interprets leading zero and hex numeric forms as non-decimal identifiers.
pub fn validate_return_table(value: &str) -> Result<(), &'static str> {
    const INVALID: &str = "请指定独立的节点路由表，不能使用系统保留表或非十进制编号";
    if value.is_empty()
        || value.len() > 64
        || value.starts_with(['-', '.'])
        || value.starts_with("0x")
        || value.starts_with("0X")
        || matches!(value, "main" | "default" | "local" | "all" | "unspec")
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    {
        return Err(INVALID);
    }
    if value.bytes().all(|c| c.is_ascii_digit()) {
        let number = value.parse::<u32>().map_err(|_| INVALID)?;
        if value.starts_with('0') || matches!(number, 0 | 253..=255) {
            return Err(INVALID);
        }
    }
    Ok(())
}

/// Refresh grants on the existing node request. The body stays a bare
/// array for older clients, including when the last entry has gone offline.
pub const MODES_HEADER: &str = "x-pmman-traffic-modes";

/// A directory needs only access entries. A current gateway needs DNS and
/// gateway settings, but never the legacy client's large per-family IP sets.
/// Old peers omit this header and keep their original JSON representation.
pub const NETWORK_VIEW_HEADER: &str = "x-pmman-network-view";
pub const COMPACT_NETWORK_VIEW: &str = "compact-v1";

/// Legacy IP lists are bounded per address family. Their combined encoded
/// node registration (including DNS) remains subject to the HTTP body limit.
pub const MAX_SPLIT_ROUTES_PER_FAMILY: usize = 100_000;
pub const MAX_NODE_CONFIG_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrafficGrants {
    pub ipv4_global: bool,
    pub ipv6_global: bool,
    pub ipv4_split: bool,
    pub ipv6_split: bool,
}
impl TrafficGrants {
    pub fn to_header(self) -> String {
        let mut fields = vec!["internal"];
        for (enabled, name) in [
            (self.ipv4_global, "ipv4_global"),
            (self.ipv6_global, "ipv6_global"),
            (self.ipv4_split, "ipv4_split"),
            (self.ipv6_split, "ipv6_split"),
        ] {
            if enabled {
                fields.push(name)
            }
        }
        fields.join(",")
    }

    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let mut fields = value.split(',').map(str::trim);
        if fields.next() != Some("internal") {
            return Err("未知的主控授权格式");
        }
        let mut grants = Self::default();
        for field in fields {
            match field {
                "ipv4_global" => grants.ipv4_global = true,
                "ipv6_global" => grants.ipv6_global = true,
                "ipv4_split" => grants.ipv4_split = true,
                "ipv6_split" => grants.ipv6_split = true,
                _ => return Err("主控返回的流量模式无效"),
            }
        }
        Ok(grants)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_grants_round_trip_all_combinations() {
        for n in 0..16 {
            let grants = TrafficGrants {
                ipv4_global: n & 1 != 0,
                ipv6_global: n & 2 != 0,
                ipv4_split: n & 4 != 0,
                ipv6_split: n & 8 != 0,
            };
            assert_eq!(TrafficGrants::parse(&grants.to_header()), Ok(grants));
        }
        assert!(TrafficGrants::parse("global").is_err());
        assert!(TrafficGrants::parse("internal,everything").is_err());
    }

    #[test]
    fn reserved_return_tables_cannot_be_selected_indirectly() {
        for invalid in [
            "0",
            "main",
            "local",
            "all",
            "default",
            "unspec",
            "253",
            "254",
            "255",
            "00",
            "0376",
            "0Xfe",
            "0xff",
            "4294967296",
            ".",
            "-x",
            "a b",
            "",
        ] {
            assert!(validate_return_table(invalid).is_err(), "{invalid}");
        }
        for valid in ["51820", "ospf_return", "node-01", "1", "256"] {
            assert!(validate_return_table(valid).is_ok());
        }
    }

    #[test]
    fn supports_loopback_and_https_with_an_optional_path_prefix() {
        for base in [
            "http://localhost:8080",
            "http://127.0.0.1",
            "http://[::1]:8080/vpn",
            "https://master.example:443/network",
            "https://[2001:db8::10]:9443",
        ] {
            assert_eq!(validate_base(base), Ok(()), "{base}");
        }
    }

    #[test]
    fn blocks_ambiguous_urls_without_echoing_the_input() {
        for base in [
            "not-an-origin",
            "//master",
            "http://host.test",
            "http://localhost.invalid",
            "http://[::1]extra",
            "https://localhost:",
            "https://a:65536",
            "https://a:zero",
            "https://:443",
            "https://a:0",
            "https://a/../b",
            "https://a/%2e%2e",
            "https://a?q=1",
            "https://name@host",
            "https://host/#private",
            "https://host\\path",
            "https://ho st",
            "https://[broken]",
            "ftp://localhost",
        ] {
            assert!(validate_base(base).is_err(), "{base}");
        }
        assert!(!validate_base("https://private@host")
            .unwrap_err()
            .contains("private"));
    }
}
