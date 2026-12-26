//! Verify the exact live return routes before skipping an unchanged peer.
//! Linux is authoritative even if the node process itself did not restart.
use super::{kernel_output, NodeConfig, PeerState, PMMAN_RETURN_RULE_PRIORITY};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    process::Command,
};

#[path = "route_journal.rs"]
mod journal;
pub(super) use journal::RouteJournal;

// Distinct from the port-forward policy (242). Deletion also requires a
// journaled host, table, and (for routes) the dedicated WireGuard device.
pub(super) const RETURN_PROTOCOL: &str = "243";

pub(super) fn kernel_peers(config: &NodeConfig) -> Result<HashMap<String, String>, String> {
    let output = kernel_output(
        Command::new(&config.wg_binary).args(["show", &config.interface, "allowed-ips"]),
        config.command_deadline,
    )?;
    if !output.status.success() {
        return Err("cannot read WireGuard peer state".into());
    }
    let mut peers = HashMap::new();
    let text = std::str::from_utf8(&output.stdout).map_err(|_| "invalid WireGuard peer state")?;
    for line in text.lines() {
        let (key, ips) = line
            .split_once('\t')
            .ok_or("invalid WireGuard peer state")?;
        if key.is_empty() || peers.insert(key.into(), ips.into()).is_some() {
            return Err("invalid WireGuard peer state".into());
        }
    }
    Ok(peers)
}

fn dump(config: &NodeConfig, family: &str, args: &[&str]) -> Result<Vec<Value>, String> {
    // Numeric output also handles local names assigned to protocol 243.
    let output = kernel_output(
        Command::new(&config.ip_binary)
            .args(["-N", "-j", family])
            .args(args),
        config.command_deadline,
    )?;
    if !output.status.success() {
        if args[0] == "route"
            && String::from_utf8_lossy(&output.stderr).contains("FIB table does not exist")
        {
            return Ok(Vec::new());
        }
        return Err(format!("cannot read return {} inventory", args[0]));
    }
    let mut rows: Vec<Value> =
        serde_json::from_slice(&output.stdout).map_err(|_| "invalid return inventory")?;
    rows.retain(|row| destination(row).is_some_and(|ip| ip.is_ipv4() == (family == "-4")));
    Ok(rows)
}

fn direct_route(item: &Value) -> bool {
    let metric = if destination(item).is_some_and(|ip| ip.is_ipv6()) {
        1024
    } else {
        0
    };
    item.as_object().is_some_and(|fields| {
        fields.keys().all(|key| {
            matches!(
                key.as_str(),
                "type"
                    | "dst"
                    | "dev"
                    | "table"
                    | "protocol"
                    | "scope"
                    | "flags"
                    | "metric"
                    | "pref"
            )
        })
    }) && item
        .get("metric")
        .is_none_or(|m| m.as_u64() == Some(metric))
        && item.get("pref").is_none_or(|pref| pref == "medium")
        && item.get("type").is_none_or(|kind| kind == "unicast")
        && item
            .get("scope")
            .is_none_or(|scope| scope == "global" || scope == "universe")
        && item
            .get("flags")
            .is_none_or(|flags| flags.as_array().is_some_and(Vec::is_empty))
}

fn direct_rule(rule: &Value) -> bool {
    rule["src"] == "all"
        && rule.get("table").is_some()
        && rule.as_object().is_some_and(|fields| {
            fields.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "priority" | "src" | "dst" | "table" | "protocol"
                )
            })
        })
}

fn tagged(item: &Value) -> bool {
    item["protocol"] == RETURN_PROTOCOL || item["protocol"].as_u64() == Some(243)
}

#[derive(Default)]
pub(super) struct ReturnInventory {
    required: bool,
    routes: HashSet<IpAddr>,
    rules: HashSet<IpAddr>,
    foreign_routes: HashSet<IpAddr>,
    legacy_routes: HashSet<IpAddr>,
    legacy_rules: HashSet<IpAddr>,
    other_rules: HashSet<IpAddr>,
    ambiguous_rules: HashSet<IpAddr>,
}

impl ReturnInventory {
    pub(super) fn read(config: &NodeConfig) -> Result<Self, String> {
        let Some(table) = config.route_table.as_deref() else {
            return Ok(Self::default());
        };
        let mut result = Self {
            required: true,
            ..Default::default()
        };
        for family in ["-4", "-6"] {
            // Filter tables in ip itself. A named table may be displayed under
            // a different alias or as its numeric identifier.
            let routes = dump(config, family, &["route", "show", "table", table])?;
            for route in routes {
                let Some(ip) = destination(&route) else {
                    continue;
                };
                if route["dev"] != config.interface || !direct_route(&route) {
                    result.foreign_routes.insert(ip);
                } else if tagged(&route) {
                    result.routes.insert(ip);
                } else if route.get("protocol").is_none() {
                    result.legacy_routes.insert(ip);
                } else {
                    result.foreign_routes.insert(ip);
                }
            }
            let rules = dump(
                config,
                family,
                &[
                    "rule",
                    "show",
                    "pref",
                    PMMAN_RETURN_RULE_PRIORITY,
                    "table",
                    table,
                ],
            )?;
            for rule in rules {
                let Some(ip) = destination(&rule) else {
                    continue;
                };
                if rule["priority"].as_u64() != Some(10000) {
                    continue;
                }
                if tagged(&rule) {
                    if !direct_rule(&rule) || !result.rules.insert(ip) {
                        result.ambiguous_rules.insert(ip);
                    }
                } else if rule.get("protocol").is_none() && direct_rule(&rule) {
                    if !result.legacy_rules.insert(ip) {
                        result.ambiguous_rules.insert(ip);
                    }
                } else {
                    result.other_rules.insert(ip);
                }
            }
        }
        Ok(result)
    }

    pub(super) fn confirms(&self, peer: &PeerState) -> bool {
        !self.required
            || [&peer.ipv4, &peer.ipv6].into_iter().all(|addr| {
                host(addr)
                    .is_some_and(|addr| self.routes.contains(&addr) && self.rules.contains(&addr))
            })
    }
}

fn host(value: &str) -> Option<IpAddr> {
    let (ip, prefix) = value
        .split_once('/')
        .map_or((value, None), |(ip, prefix)| (ip, Some(prefix)));
    let ip = ip.parse::<IpAddr>().ok()?;
    if prefix.is_some_and(|s| s != if ip.is_ipv4() { "32" } else { "128" }) {
        return None;
    }
    Some(ip)
}
fn destination(item: &Value) -> Option<IpAddr> {
    host(item.get("dst")?.as_str()?)
}

/// Both comma-separated fixture output and wg's space-separated records are
/// supported. A non-host prefix or additional addresses must be reconciled.
pub(super) fn wg_addresses(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|a| !a.is_empty() && *a != "(none)")
}

pub(super) fn exact_peer(value: &str, peer: &PeerState) -> bool {
    let mut tokens = wg_addresses(value);
    let (Some(first), Some(second), None) = (tokens.next(), tokens.next(), tokens.next()) else {
        return false;
    };
    let (v4, v6) = if first.contains(':') {
        (second, first)
    } else {
        (first, second)
    };
    // Master device records use bare hosts. wg always emits CIDRs. Compare
    // parsed addresses so a normal poll never tears down a live handshake.
    host(v4).is_some_and(|ip| ip.is_ipv4() && Some(ip) == host(&peer.ipv4))
        && host(v6).is_some_and(|ip| ip.is_ipv6() && Some(ip) == host(&peer.ipv6))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_accept_a_network_or_extra_routes_in_place_of_two_exact_hosts() {
        let peer = PeerState {
            public_key: "fixture".into(),
            ipv4: "10.0.0.2/32".into(),
            ipv6: "fd01::2/128".into(),
            config_version: 4,
        };
        for valid in ["10.0.0.2/32 fd01::2/128", "fd01::2/128, 10.0.0.2/32"] {
            assert!(exact_peer(valid, &peer));
        }
        for invalid in [
            "10.0.0.0/24 fd01::2/128",
            "10.0.0.2/32",
            "(none)",
            "10.0.0.2/32 fd01::2/128 ::/0",
        ] {
            assert!(!exact_peer(invalid, &peer))
        }
        let mut raw = peer;
        raw.ipv4 = "10.0.0.2".into();
        raw.ipv6 = "fd01:0000:0:0:0:0:0:0002".into();
        assert!(exact_peer("fd01::2/128 10.0.0.2/32", &raw));
        assert!(!exact_peer("fd01::2/64 10.0.0.2/32", &raw));
        raw.ipv4 = "10.0.0.2/24".into();
        assert!(!exact_peer("fd01::2/128 10.0.0.2/32", &raw));
    }
}
