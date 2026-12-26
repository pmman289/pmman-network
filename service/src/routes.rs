//! Compose routes and the associated encrypted peer selection.
use super::*;

pub(super) struct ComposedRoutes {
    pub(super) routes: Vec<String>,
    pub(super) metadata: Option<split_routes::Metadata>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SplitRouteDiagnostics {
    pub(super) source: Option<String>,
    pub(super) version: Option<String>,
    pub(super) snapshot: Option<String>,
    pub(super) ipv4_count: u32,
    pub(super) ipv6_count: u32,
    pub(super) install_ms: u64,
}

pub(super) fn compose_routes(config: &DeviceConfig) -> Result<ComposedRoutes, String> {
    let Some(source) = config.split_route_source.as_deref() else {
        // A response from an older master already contains the complete route
        // policy. Preserve that wire-compatible behavior for old clients and
        // old servers while still enforcing the selected internal-mode
        // boundary: a stale default route must never capture public traffic.
        let mut routes = config.routes.clone();
        strip_unrequested_defaults(config, &mut routes);
        return Ok(ComposedRoutes {
            routes,
            metadata: None,
        });
    };
    if source != split_routes::SOURCE {
        return Err(format!("主控返回了不支持的分流规则来源：{source}"));
    }
    let snapshot = split_routes::snapshot()?;
    let uses_split = config.ipv4_mode == "split" || config.ipv6_mode == "split";
    let ipv4_mode = pmman_client_core::routing::TrafficMode::parse(&config.ipv4_mode)
        .map_err(|error| error.to_string())?;
    let ipv6_mode = pmman_client_core::routing::TrafficMode::parse(&config.ipv6_mode)
        .map_err(|error| error.to_string())?;
    let composed = pmman_client_core::routing::compose_routes(
        &config.routes,
        ipv4_mode,
        ipv6_mode,
        Some(snapshot),
    )
    .map_err(|error| error.to_string())?;
    Ok(ComposedRoutes {
        routes: composed.routes,
        metadata: uses_split.then(|| snapshot.metadata.clone()),
    })
}

pub(super) fn strip_unrequested_defaults(config: &DeviceConfig, routes: &mut Vec<String>) {
    routes.retain(|route| {
        let route = route.trim();
        if config.ipv4_mode == "internal"
            && matches!(route, "0.0.0.0/0" | "0.0.0.0/1" | "128.0.0.0/1")
        {
            return false;
        }
        if config.ipv6_mode == "internal" && matches!(route, "::/0" | "::/1" | "8000::/1") {
            return false;
        }
        true
    });
}

pub(super) fn wireguard_allowed_ips(config: &DeviceConfig, routes: &[String]) -> Vec<String> {
    let ipv6_mode = pmman_client_core::routing::TrafficMode::parse(&config.ipv6_mode)
        .unwrap_or(pmman_client_core::routing::TrafficMode::Internal);
    pmman_client_core::routing::wireguard_allowed_ips(
        ipv6_mode,
        config.gateway_ipv4.as_deref(),
        config.gateway_ipv6.as_deref(),
        routes,
    )
}
