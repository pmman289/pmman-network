//! Verify the exact live return routes before skipping an unchanged peer.
//! Linux is authoritative even if the node process itself did not restart.
use super::{host_route, kernel_output, NodeConfig, PeerState, PMMAN_RETURN_RULE_PRIORITY};
use serde_json::Value;
use std::{collections::HashSet, net::IpAddr, process::Command};

#[derive(Default)]
pub(super) struct ReturnInventory {
    required: bool,
    installed: HashSet<IpAddr>,
}

impl ReturnInventory {
    pub(super) fn read(config: &NodeConfig) -> Self {
        let Some(table) = config.route_table.as_deref() else {
            return Self::default();
        };
        let mut result = Self {
            required: true,
            ..Default::default()
        };
        for family in ["-4", "-6"] {
            let read = |args: &[&str]| -> Option<Vec<Value>> {
                let output = kernel_output(
                    Command::new(&config.ip_binary)
                        .args(["-j", family])
                        .args(args),
                    config.command_deadline,
                )
                .ok()?;
                if !output.status.success() {
                    return None;
                }
                serde_json::from_slice(&output.stdout).ok()
            };
            // An absent/unreadable table forces normal idempotent installation.
            let Some(routes) = read(&["route", "show", "table", table, "dev", &config.interface])
            else {
                continue;
            };
            let Some(rules) = read(&["rule", "show", "pref", PMMAN_RETURN_RULE_PRIORITY]) else {
                continue;
            };
            let addresses = routes
                .iter()
                .filter(|r| {
                    r.get("gateway").is_none()
                        && r.get("multipath").is_none()
                        && r.get("type")
                            .and_then(Value::as_str)
                            .is_none_or(|kind| kind == "unicast")
                        && r.get("scope")
                            .and_then(Value::as_str)
                            .is_none_or(|scope| scope == "global" || scope == "universe")
                        && r.get("flags")
                            .and_then(Value::as_array)
                            .is_none_or(Vec::is_empty)
                })
                .filter_map(destination)
                .collect::<HashSet<_>>();
            for rule in rules {
                let matches = rule.get("table").is_some_and(|v| {
                    v.as_str() == Some(table) || v.as_u64().is_some_and(|n| n.to_string() == table)
                }) && rule.get("priority").and_then(Value::as_u64) == Some(10000)
                    && rule.get("src").and_then(Value::as_str) == Some("all")
                    && ["iif", "oif", "fwmark", "not", "ipproto", "from", "goto"]
                        .iter()
                        .all(|k| rule.get(*k).is_none());
                if matches {
                    if let Some(ip) = destination(&rule).filter(|a| addresses.contains(a)) {
                        result.installed.insert(ip);
                    }
                }
            }
        }
        result
    }
    pub(super) fn confirms(&self, peer: &PeerState) -> bool {
        !self.required
            || [&peer.ipv4, &peer.ipv6]
                .into_iter()
                .all(|addr| host(addr).is_some_and(|addr| self.installed.contains(&addr)))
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
    host_route(v4, 32).is_ok_and(|ip| ip == peer.ipv4)
        && host_route(v6, 128).is_ok_and(|ip| ip == peer.ipv6)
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
    }
}
