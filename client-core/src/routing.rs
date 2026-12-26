use crate::{
    errors::{CoreError, Phase},
    platform::RouteSpec,
    split_routes::Snapshot,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrafficMode {
    Internal,
    Split,
    Global,
}

impl TrafficMode {
    pub fn parse(value: &str) -> Result<Self, CoreError> {
        match value {
            "internal" => Ok(Self::Internal),
            "split" => Ok(Self::Split),
            "global" => Ok(Self::Global),
            _ => Err(CoreError::new("invalid_traffic_mode", Phase::Prepare)),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteComposition {
    pub routes: Vec<String>,
    pub used_split_routes: bool,
    pub ipv4_prefix_count: usize,
    pub ipv6_prefix_count: usize,
}

pub fn compose_routes(
    base_routes: &[String],
    ipv4_mode: TrafficMode,
    ipv6_mode: TrafficMode,
    snapshot: Option<&Snapshot>,
) -> Result<RouteComposition, CoreError> {
    let mut routes = base_routes.to_vec();
    let mut used_split_routes = false;
    let mut ipv4_prefix_count = 0;
    let mut ipv6_prefix_count = 0;

    match (ipv4_mode, ipv6_mode) {
        (TrafficMode::Split, _) | (_, TrafficMode::Split) => {
            let snapshot = snapshot
                .ok_or_else(|| CoreError::new("split_route_snapshot_missing", Phase::Prepare))?;
            if ipv4_mode == TrafficMode::Split {
                routes.extend(snapshot.ipv4.iter().cloned());
                ipv4_prefix_count = snapshot.ipv4.len();
            }
            if ipv6_mode == TrafficMode::Split {
                routes.extend(snapshot.ipv6.iter().cloned());
                ipv6_prefix_count = snapshot.ipv6.len();
            }
            used_split_routes = true;
        }
        _ => {}
    }

    if ipv4_mode == TrafficMode::Global {
        routes.extend(["0.0.0.0/1".into(), "128.0.0.0/1".into()]);
    }
    if ipv6_mode == TrafficMode::Global {
        routes.extend(["::/1".into(), "8000::/1".into()]);
    }

    routes.retain(|route| {
        let route = route.trim();
        !(ipv4_mode == TrafficMode::Internal
            && matches!(route, "0.0.0.0/0" | "0.0.0.0/1" | "128.0.0.0/1"))
            && !(ipv6_mode == TrafficMode::Internal
                && matches!(route, "::/0" | "::/1" | "8000::/1"))
    });
    routes.sort();
    routes.dedup();

    Ok(RouteComposition {
        routes,
        used_split_routes,
        ipv4_prefix_count,
        ipv6_prefix_count,
    })
}

pub fn gateway_allowed_ips(gateway_v4: Option<&str>, gateway_v6: Option<&str>) -> Vec<String> {
    let mut result = Vec::new();
    if let Some(value) = gateway_v4.and_then(host_part) {
        result.push(format!("{value}/32"));
    }
    if let Some(value) = gateway_v6.and_then(host_part) {
        result.push(format!("{value}/128"));
    }
    result
}

pub fn wireguard_allowed_ips(
    ipv6_mode: TrafficMode,
    gateway_v4: Option<&str>,
    gateway_v6: Option<&str>,
    routes: &[String],
) -> Vec<String> {
    let mut allowed = gateway_allowed_ips(gateway_v4, gateway_v6);
    if matches!(ipv6_mode, TrafficMode::Internal | TrafficMode::Split) {
        allowed.push("::/0".into());
    }
    allowed.extend(routes.iter().cloned());
    allowed.sort();
    allowed.dedup();
    allowed
}

/// Build the explicit Windows/Linux routes for a connection. The WireGuard
/// cryptokey selector and the OS route table are separate concerns: this
/// function produces the latter's deterministic, owned route set.
pub fn plan_route_specs(
    assigned_routes: &[String],
    gateway_v4: Option<&str>,
    gateway_v6: Option<&str>,
    ipv6_mode: TrafficMode,
) -> Result<Vec<RouteSpec>, CoreError> {
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |value: &str, metric: u32| -> Result<(), CoreError> {
        let (address, prefix) = value
            .trim()
            .split_once('/')
            .ok_or_else(|| CoreError::new("route_prefix_missing", Phase::Routes).source(value))?;
        let address = address
            .parse::<std::net::IpAddr>()
            .map_err(|_| CoreError::new("route_address_invalid", Phase::Routes).source(value))?;
        let prefix = prefix
            .parse::<u8>()
            .map_err(|_| CoreError::new("route_prefix_invalid", Phase::Routes).source(value))?;
        let maximum = if address.is_ipv4() { 32 } else { 128 };
        if prefix > maximum {
            return Err(CoreError::new("route_prefix_out_of_range", Phase::Routes).source(value));
        }
        // Normalize the address to the network boundary before handing it to
        // an adapter. Windows otherwise treats a host-bit route differently
        // across API versions.
        let network = match address {
            std::net::IpAddr::V4(value) => {
                let raw = u32::from(value);
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - prefix)
                };
                std::net::IpAddr::V4(std::net::Ipv4Addr::from(raw & mask))
            }
            std::net::IpAddr::V6(value) => {
                let raw = u128::from(value);
                let mask = if prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - prefix)
                };
                std::net::IpAddr::V6(std::net::Ipv6Addr::from(raw & mask))
            }
        };
        let cidr = format!("{network}/{prefix}");
        let route = RouteSpec { cidr, metric };
        if seen.insert(route.clone()) {
            result.push(route);
        }
        Ok(())
    };
    if let Some(value) = gateway_v4.and_then(host_address) {
        add(&format!("{value}/32"), 5)?;
    }
    if let Some(value) = gateway_v6.and_then(host_address) {
        add(&format!("{value}/128"), 5)?;
    }
    for route in assigned_routes {
        add(route, 5)?;
    }
    if ipv6_mode != TrafficMode::Global {
        add("::/0", 5000)?;
    }
    Ok(result)
}

fn host_address(value: &str) -> Option<String> {
    let (address, _) = value.split_once('/')?;
    address
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|_| address.to_string())
}

fn host_part(value: &str) -> Option<String> {
    let address = value
        .split_once('/')
        .map(|(address, _)| address)
        .unwrap_or(value);
    address
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|_| address.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_mode_removes_stale_defaults() {
        let result = compose_routes(
            &["10.0.0.0/8".into(), "0.0.0.0/0".into(), "::/0".into()],
            TrafficMode::Internal,
            TrafficMode::Internal,
            None,
        )
        .unwrap();
        assert_eq!(result.routes, vec!["10.0.0.0/8"]);
    }

    #[test]
    fn split_mode_only_adds_requested_families() {
        let snapshot = Snapshot::for_test(vec!["8.8.8.0/24"], vec!["2001:4860::/32"]);
        let result = compose_routes(
            &[],
            TrafficMode::Split,
            TrafficMode::Internal,
            Some(&snapshot),
        )
        .unwrap();
        assert_eq!(result.ipv4_prefix_count, 1);
        assert_eq!(result.ipv6_prefix_count, 0);
        assert!(result.routes.contains(&"8.8.8.0/24".into()));
    }

    #[test]
    fn allowed_ips_keep_ipv6_reply_path() {
        let allowed = wireguard_allowed_ips(
            TrafficMode::Internal,
            Some("10.0.0.1/24"),
            Some("2001:db8::1/64"),
            &[],
        );
        assert!(allowed.contains(&"10.0.0.1/32".into()));
        assert!(allowed.contains(&"2001:db8::1/128".into()));
        assert!(allowed.contains(&"::/0".into()));
    }

    #[test]
    fn route_plan_adds_gateway_and_only_non_global_ipv6_fallback() {
        let routes = plan_route_specs(
            &["10.88.0.10/32".into()],
            Some("10.88.0.1/32"),
            Some("2001:db8::1/128"),
            TrafficMode::Internal,
        )
        .unwrap();
        assert!(routes.contains(&RouteSpec {
            cidr: "10.88.0.1/32".into(),
            metric: 5
        }));
        assert!(routes.contains(&RouteSpec {
            cidr: "2001:db8::1/128".into(),
            metric: 5
        }));
        assert!(routes.contains(&RouteSpec {
            cidr: "::/0".into(),
            metric: 5000
        }));
        let global = plan_route_specs(&[], None, None, TrafficMode::Global).unwrap();
        assert!(global.is_empty());
    }
}
