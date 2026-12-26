//! Physical node registration, operator settings and client access entries.
use super::*;
use db::{hashed_node_token, node_token_hash};
#[path = "gateway_reservations.rs"]
mod gateway_reservations;
#[path = "gateway_transition.rs"]
mod gateway_transition;
use gateway_transition::{GatewayTransition, GATEWAY_PROTOCOL};

fn default_true() -> bool {
    true
}

pub(super) fn default_probe_mode() -> String {
    "udp".to_owned()
}

pub(super) fn normalize_probe_mode(value: &str) -> Option<String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "udp" => Some("udp".into()),
        "icmp" => Some("icmp".into()),
        _ => None,
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Node {
    #[serde(default)]
    pub(super) rate_limit: NodeRateLimit,
    #[serde(default)]
    pub(super) resource_version: Option<String>,
    #[serde(default)]
    pub(super) desired_resource_version: Option<String>,
    pub(super) node_id: String,
    pub(super) name: String,
    pub(super) wireguard_endpoint: String,
    #[serde(default)]
    pub(super) probe_endpoint: String,
    #[serde(default)]
    pub(super) network: NodeNetworkConfig,
    #[serde(default)]
    pub(super) network_override: Option<NodeNetworkConfig>,
    #[serde(default)]
    pub(super) gateway_protocol: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) gateway_transition: Option<GatewayTransition>,
    #[serde(skip)]
    pub(super) applied: Vec<AppliedNodePeer>,
    #[serde(skip)]
    pub(super) sync_errors: Vec<NodeSyncError>,
    #[serde(skip)]
    pub(super) applied_route_table: Option<String>,
    #[serde(skip)]
    pub(super) cleanup_ok: bool,
    #[serde(skip)]
    pub(super) cleanup_only: bool,
    #[serde(skip)]
    pub(super) port_forward_applied: Vec<pmman_protocol::AppliedPortForward>,
    #[serde(skip)]
    pub(super) port_forward_errors: Vec<pmman_protocol::PortForwardSyncError>,
    pub(super) region: Option<String>,
    pub(super) server_public_key: String,
    #[serde(default)]
    pub(super) wireguard_interface: Option<String>,
    #[serde(default)]
    pub(super) port_forward_snat_ipv4: Option<String>,
    pub(super) route_table: Option<String>,
    pub(super) node_token: String,
    pub(super) last_seen_at: DateTime<Utc>,
    pub(super) enabled: bool,
    #[serde(default = "default_true")]
    pub(super) connectable: bool,
    pub(super) registered: bool,
    #[serde(default)]
    pub(super) wireguard_endpoint_override: Option<String>,
    #[serde(default)]
    pub(super) probe_endpoint_override: Option<String>,
    #[serde(default)]
    pub(super) region_override: Option<String>,
    #[serde(default)]
    pub(super) server_public_key_override: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeAccessEntry {
    pub(super) entry_id: String,
    pub(super) node_id: String,
    pub(super) name: String,
    pub(super) region: Option<String>,
    pub(super) wireguard_endpoint: String,
    pub(super) probe_endpoint: String,
    #[serde(default = "default_probe_mode")]
    pub(super) probe_mode: String,
    pub(super) enabled: bool,
    pub(super) sort_order: i32,
    pub(super) is_default: bool,
}

#[derive(Deserialize)]
pub(super) struct NodeAccessEntryRequest {
    pub(super) name: String,
    pub(super) region: Option<String>,
    pub(super) wireguard_endpoint: String,
    pub(super) probe_endpoint: String,
    #[serde(default = "default_probe_mode")]
    pub(super) probe_mode: String,
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) sort_order: i32,
    #[serde(default)]
    pub(super) is_default: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClientNodeEntrySummary {
    pub(super) entry_id: String,
    pub(super) node_id: String,
    pub(super) physical_node_id: String,
    pub(super) name: String,
    pub(super) region: Option<String>,
    pub(super) wireguard_endpoint: String,
    pub(super) probe_endpoint: String,
    #[serde(default = "default_probe_mode")]
    pub(super) probe_mode: String,
    pub(super) healthy: bool,
    pub(super) node_healthy: bool,
    pub(super) latency_ms: Option<u64>,
    pub(super) sort_order: i32,
    pub(super) rate_limit: NodeRateLimit,
    pub(super) server_public_key: String,
    pub(super) wireguard_interface: Option<String>,
    pub(super) route_table: Option<String>,
    pub(super) enabled: bool,
    pub(super) connectable: bool,
    pub(super) last_seen_at: DateTime<Utc>,
    pub(super) registered: bool,
    pub(super) resource_version: Option<String>,
    pub(super) desired_resource_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) network: Option<NodeNetworkConfig>,
}

#[derive(Deserialize)]
pub(super) struct NodeRegistrationRequest {
    #[serde(default)]
    pub(super) gateway_protocol: u8,
    pub(super) node_id: String,
    pub(super) name: String,
    pub(super) wireguard_endpoint: String,
    pub(super) probe_endpoint: String,
    #[serde(default)]
    pub(super) network: NodeNetworkConfig,
    pub(super) region: Option<String>,
    pub(super) server_public_key: String,
    pub(super) route_table: Option<String>,
    #[serde(default)]
    pub(super) wireguard_interface: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeSummary {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) pending_gateway_addresses: Vec<IpAddr>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) gateway_upgrade_required: bool,
    pub(super) rate_limit: NodeRateLimit,
    pub(super) node_id: String,
    pub(super) name: String,
    pub(super) probe_endpoint: String,
    pub(super) region: Option<String>,
    pub(super) server_public_key: String,
    pub(super) wireguard_interface: Option<String>,
    pub(super) port_forward_snat_ipv4: Option<String>,
    pub(super) route_table: Option<String>,
    pub(super) enabled: bool,
    pub(super) connectable: bool,
    pub(super) healthy: bool,
    pub(super) last_seen_at: DateTime<Utc>,
    pub(super) registered: bool,
    pub(super) wireguard_endpoint: String,
    pub(super) resource_version: Option<String>,
    pub(super) desired_resource_version: Option<String>,
    pub(super) network: NodeNetworkConfig,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeBirdConfigResponse {
    pub(super) node_id: String,
    pub(super) interface: Option<String>,
    pub(super) route_table: Option<String>,
    pub(super) ready: bool,
    pub(super) warnings: Vec<String>,
    pub(super) file_name: String,
    pub(super) config: String,
    pub(super) ospf_ipv4_filter_snippet: String,
    pub(super) ospf_ipv6_filter_snippet: String,
    pub(super) installation_steps: Vec<String>,
    pub(super) verification_commands: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct NodeHeartbeatResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) gateway_transition: Option<GatewayTransition>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) cleanup_only: bool,
    #[serde(default)]
    pub(super) relay_peers: Vec<pmman_protocol::p2p::RelayPeer>,
    pub(super) revoked: Vec<NodePeer>,
    pub(super) active: Vec<ActiveNodePeer>,
    pub(super) route_table: Option<String>,
    #[serde(default)]
    pub(super) network: NodeNetworkConfig,
    #[serde(default)]
    pub(super) release: Option<NodeRelease>,
    #[serde(default)]
    pub(super) geosite: Option<pmman_protocol::GeositeConfig>,
    #[serde(default)]
    pub(super) port_forwards: Vec<pmman_protocol::NodePortForward>,
    #[serde(default)]
    pub(super) revoked_forward_ids: Vec<String>,
    #[serde(default)]
    pub(super) port_forward_snat_ipv4: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct NodePeer {
    pub(super) device_id: Uuid,
    pub(super) public_key: String,
    pub(super) ipv4: String,
    pub(super) ipv6: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct ActiveNodePeer {
    pub(super) device_id: Uuid,
    pub(super) public_key: String,
    pub(super) ipv4: String,
    pub(super) ipv6: String,
    pub(super) config_version: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct AppliedNodePeer {
    pub(super) device_id: Uuid,
    pub(super) public_key: String,
    pub(super) config_version: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct NodeSyncError {
    pub(super) device_id: Uuid,
    pub(super) public_key: String,
    pub(super) config_version: u64,
    pub(super) error: String,
}

#[derive(Default, Deserialize)]
pub(super) struct NodeHeartbeatRequest {
    #[serde(default)]
    pub(super) applied_gateway_transition: Option<Uuid>,
    #[serde(default)]
    pub(super) cleanup_only: bool,
    #[serde(default)]
    pub(super) applied: Vec<AppliedNodePeer>,
    #[serde(default)]
    pub(super) errors: Vec<NodeSyncError>,
    pub(super) route_table: Option<String>,
    pub(super) network: Option<NodeNetworkConfig>,
    #[serde(default)]
    pub(super) cleanup_ok: bool,
    #[serde(default)]
    pub(super) resource_version: Option<String>,
    #[serde(default)]
    pub(super) applied_port_forwards: Vec<pmman_protocol::AppliedPortForward>,
    #[serde(default)]
    pub(super) port_forward_errors: Vec<pmman_protocol::PortForwardSyncError>,
    #[serde(default)]
    pub(super) released_forward_ids: Vec<String>,
}

// Missing = leave unchanged. An explicit JSON null clears the route table.
fn route_change<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
pub(super) struct NodeSettingsRequest {
    #[serde(default)]
    // Older callers changing routing must not silently remove a bandwidth cap.
    pub(super) rate_limit: Option<NodeRateLimit>,
    #[serde(default, deserialize_with = "route_change")]
    pub(super) route_table: Option<Option<String>>,
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) connectable: Option<bool>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) region: Option<String>,
    #[serde(default)]
    pub(super) wireguard_endpoint: Option<String>,
    #[serde(default)]
    pub(super) probe_endpoint: Option<String>,
    #[serde(default)]
    pub(super) network: Option<NodeNetworkConfig>,
    #[serde(default)]
    pub(super) port_forward_snat_ipv4: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct NodeReleaseRequest {
    pub(super) version: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct NodeEnrollmentRequest {
    pub(super) node_id: String,
    pub(super) name: String,
    pub(super) region: Option<String>,
    pub(super) route_table: Option<String>,
    #[serde(default)]
    pub(super) network: NodeNetworkConfig,
    #[serde(default = "default_true")]
    pub(super) connectable: bool,
    #[serde(default)]
    pub(super) wireguard_interface: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct NodeEnrollmentResponse {
    pub(super) node: NodeSummary,
    pub(super) node_token: String,
}

pub(super) fn node_is_healthy(node: &Node) -> bool {
    node.registered
        && node.enabled
        && !node.cleanup_only
        && node.last_seen_at > Utc::now() - Duration::seconds(15)
}

pub(super) fn node_is_connectable(node: &Node) -> bool {
    node.connectable && node.gateway_transition.is_none() && node_is_healthy(node)
}

fn access_entries_for_node(state: &AppState, node: &Node) -> Vec<NodeAccessEntry> {
    let entries: Vec<_> = state
        .node_access_entries
        .read()
        .expect("access entry registry poisoned")
        .values()
        .filter(|entry| entry.node_id == node.node_id)
        .cloned()
        .collect();
    if entries.is_empty() && !node.wireguard_endpoint.is_empty() && !node.probe_endpoint.is_empty()
    {
        vec![default_access_entry(node)]
    } else {
        entries
    }
}

/// Only copy data used by this connection. In particular, the node's peer
/// reports and legacy split tables are never needed for a built-in client.
pub(super) struct ConnectionNode {
    pub(super) node_id: String,
    pub(super) gateway: GatewayConfig,
    pub(super) rate_limit: NodeRateLimit,
    pub(super) network: NodeNetworkConfig,
}

impl ConnectionNode {
    pub(super) fn snapshot(node: &Node, compact: bool) -> Self {
        Self {
            node_id: node.node_id.clone(),
            gateway: gateway_for_node(node),
            rate_limit: node.rate_limit,
            network: network_view(node, compact),
        }
    }
}

pub(super) fn resolve_client_entry(
    state: &AppState,
    entry_id: Option<&str>,
    legacy_node_id: Option<&str>,
    compact: bool,
) -> Result<(ConnectionNode, NodeAccessEntry), String> {
    let nodes = state.nodes.read().expect("node registry poisoned");
    let entries = state
        .node_access_entries
        .read()
        .expect("access entry registry poisoned");
    let entry = if let Some(id) = entry_id {
        Some(entries.get(id).cloned().ok_or("所选接入入口不存在")?)
    } else {
        legacy_node_id.and_then(|id| entries.values().find(|entry| entry.entry_id == id).cloned())
    };
    let (node, entry) = if let Some(entry) = entry {
        let node = nodes.get(&entry.node_id).ok_or("所属物理节点不存在")?;
        (node, entry)
    } else if let Some(node_id) = legacy_node_id {
        let node = nodes.get(node_id).ok_or("所选节点不存在")?;
        let mut node_entries: Vec<_> = entries
            .values()
            .filter(|entry| entry.node_id == node.node_id)
            .cloned()
            .collect();
        if node_entries.is_empty()
            && !node.wireguard_endpoint.is_empty()
            && !node.probe_endpoint.is_empty()
        {
            node_entries.push(default_access_entry(node));
        }
        let entry = node_entries
            .iter()
            .find(|entry| entry.is_default)
            .cloned()
            .or_else(|| node_entries.into_iter().next())
            .ok_or("该物理节点没有接入入口")?;
        (node, entry)
    } else {
        return Err("必须指定接入入口".into());
    };
    if node.gateway_transition.is_some() {
        return Err(node.gateway_wait_message().into());
    }
    if !entry.enabled || !node_is_connectable(node) {
        return Err("所选接入入口已禁用或物理节点离线，请刷新节点列表".into());
    }
    Ok((ConnectionNode::snapshot(node, compact), entry))
}

fn node_summary(node: &Node) -> NodeSummary {
    NodeSummary {
        pending_gateway_addresses: node.pending_gateways().to_vec(),
        gateway_upgrade_required: node.registered
            && node.gateway_transition.is_some()
            && node.gateway_protocol != GATEWAY_PROTOCOL,
        rate_limit: node.rate_limit,
        node_id: node.node_id.clone(),
        name: node.name.clone(),
        probe_endpoint: node.probe_endpoint.clone(),
        region: node.region.clone(),
        server_public_key: node.server_public_key.clone(),
        wireguard_interface: node.wireguard_interface.clone(),
        port_forward_snat_ipv4: node.port_forward_snat_ipv4.clone(),
        route_table: node.route_table.clone(),
        enabled: node.enabled,
        connectable: node.connectable,
        healthy: node_is_healthy(node),
        last_seen_at: node.last_seen_at,
        registered: node.registered,
        wireguard_endpoint: node.wireguard_endpoint.clone(),
        resource_version: node.resource_version.clone(),
        desired_resource_version: node.desired_resource_version.clone(),
        network: node_network(node),
    }
}

const PMMAN_NETWORK_BIRD_TEMPLATE: &str = include_str!("../../config/bird/pmman_network.conf");

pub(super) fn node_bird_config(node: &Node) -> NodeBirdConfigResponse {
    let interface = node
        .wireguard_interface
        .as_deref()
        .filter(|value| valid_linux_interface(value))
        .map(str::to_owned);
    let route_table = node.route_table.clone();
    let mut warnings = Vec::new();
    let numeric_table = route_table
        .as_deref()
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0);

    if route_table.is_none() {
        warnings.push("节点尚未配置返回路由表，BIRD 不会学习客户端 /32 和 /128 路由".into());
    } else if numeric_table.is_none() {
        warnings.push(format!(
            "返回路由表 {} 是名称而不是数字表号，请先在节点上查询对应的 Linux 数字表号",
            route_table.as_deref().unwrap_or_default()
        ));
    }
    if interface.is_none() {
        warnings.push(if node.wireguard_interface.is_some() {
            "节点保存的 WireGuard 接口名无效，请重新注册节点后再生成模板".into()
        } else {
            "节点尚未上报 WireGuard 接口名，请将模板中的接口占位值替换为实际接口".into()
        });
    }

    let table_value = numeric_table
        .map(|value| value.to_string())
        .unwrap_or_else(|| "0".into());
    let interface_value = interface
        .as_deref()
        .unwrap_or("REPLACE_WITH_WIREGUARD_INTERFACE");
    let mut config = PMMAN_NETWORK_BIRD_TEMPLATE
        .replace(
            "define PMMAN_NETWORK_KERNEL_TABLE = 52001;",
            &format!("define PMMAN_NETWORK_KERNEL_TABLE = {table_value};"),
        )
        .replace(
            "define PMMAN_NETWORK_INTERFACE = \"wgnetport\";",
            &format!("define PMMAN_NETWORK_INTERFACE = \"{interface_value}\";"),
        )
        .replace(
            "interface \"wgnetport\";",
            &format!("interface \"{interface_value}\";"),
        );
    if numeric_table.is_none() || interface.is_none() {
        config = format!(
            "# 未完成模板：应用前必须替换下方标记的占位值。\n# 主控不会自动修改节点上的 BIRD 配置。\n\n{config}"
        );
    }

    let ready = numeric_table.is_some() && interface.is_some();
    let node_id = node.node_id.clone();
    let table_for_commands = route_table
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or("<route-table>");
    let verification_commands = vec![
        "bird -p -c /etc/bird/bird.conf".into(),
        "birdc show protocols all".into(),
        "birdc show route protocol pmman_network_direct".into(),
        "birdc show route protocol pmman_network_kernel_v4".into(),
        "birdc show route protocol pmman_network_kernel_v6".into(),
        "birdc show route export internal_ospf".into(),
        "birdc show route export internal_ospf_v6".into(),
        format!("ip -4 route show table {table_for_commands}"),
        format!("ip -6 route show table {table_for_commands}"),
    ];
    let installation_steps = vec![
        "install -m 0644 <downloaded-file> /etc/bird/pmman_network.conf".into(),
        "在 /etc/bird/bird.conf 中加入：include \"/etc/bird/pmman_network.conf\";".into(),
        "将 IPv4/IPv6 OSPF export filter 中的 pmman_network 规则加入现有过滤器".into(),
        "将现有 kernel export filter 中的 pmman_network 协议加入拒绝规则，避免回写主表".into(),
        "bird -p -c /etc/bird/bird.conf && birdc configure".into(),
    ];
    NodeBirdConfigResponse {
        node_id: node_id.clone(),
        interface,
        route_table,
        ready,
        warnings,
        file_name: format!("pmman_network-{node_id}.conf"),
        config,
        ospf_ipv4_filter_snippet: "if proto = \"pmman_network_direct\" || proto = \"pmman_network_kernel_v4\" then accept;".into(),
        ospf_ipv6_filter_snippet: "if proto = \"pmman_network_direct\" || proto = \"pmman_network_kernel_v6\" then accept;".into(),
        installation_steps,
        verification_commands,
    }
}

pub(super) fn node_network(node: &Node) -> NodeNetworkConfig {
    network_view(node, false)
}

fn compact_requested(headers: &HeaderMap) -> bool {
    headers
        .get(pmman_protocol::control::NETWORK_VIEW_HEADER)
        .is_some_and(|v| v == pmman_protocol::control::COMPACT_NETWORK_VIEW)
}

fn network_view(node: &Node, compact: bool) -> NodeNetworkConfig {
    let original = node.network_override.as_ref().unwrap_or(&node.network);
    let mut network = if compact {
        // Do not clone up to 200,000 legacy route strings on every poll.
        NodeNetworkConfig {
            ipv4_split_routes: None,
            ipv6_split_routes: None,
            dns_servers: original.dns_servers.clone(),
            pmmandns_upstreams: original.pmmandns_upstreams.clone(),
            pmmandns_domestic_upstreams: original.pmmandns_domestic_upstreams.clone(),
            pmmandns_foreign_upstreams: original.pmmandns_foreign_upstreams.clone(),
            pmmandns_domestic_rules: original.pmmandns_domestic_rules.clone(),
            pmmandns_foreign_rules: original.pmmandns_foreign_rules.clone(),
            pmmandns_default_group: original.pmmandns_default_group.clone(),
            pmmandns_rules: original.pmmandns_rules.clone(),
            pmmandns_geosite: original.pmmandns_geosite.clone(),
            pmmandns_geosite_enabled: original.pmmandns_geosite_enabled,
            gateway_ipv4: original.gateway_ipv4.clone(),
            gateway_ipv6: original.gateway_ipv6.clone(),
        }
    } else {
        original.clone()
    };
    network.apply_managed_dns_defaults();
    if network.dns_servers.is_empty() && pmmandns_enabled(&network) {
        network.dns_servers = [
            network.gateway_ipv4.as_deref(),
            network.gateway_ipv6.as_deref(),
        ]
        .into_iter()
        .filter_map(|value| value.and_then(|value| value.split('/').next()))
        .map(str::to_owned)
        .collect();
    }
    network
}

pub(super) fn gateway_for_node(node: &Node) -> GatewayConfig {
    GatewayConfig {
        interface: None,
        server_public_key: node.server_public_key.clone(),
        endpoint: node.wireguard_endpoint.clone(),
        wg_binary: String::new(),
    }
}

fn valid_linux_interface(value: &str) -> bool {
    !value.is_empty()
        && value != "lo"
        && !value.starts_with(['-', '.'])
        && value.len() <= 15
        && value.bytes().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, b'_' | b'-' | b'.')
        })
}

pub(super) fn validate_optional_linux_interface(
    value: Option<&str>,
) -> Result<Option<String>, String> {
    let value = value.map(str::trim).filter(|value| !value.is_empty());
    if let Some(value) = value {
        if !valid_linux_interface(value) {
            return Err(format!("WireGuard 接口名无效：{value}"));
        }
        return Ok(Some(value.to_owned()));
    }
    Ok(None)
}

pub(super) fn validate_route_table(value: &str) -> Result<String, String> {
    pmman_protocol::control::validate_return_table(value).map_err(str::to_owned)?;
    Ok(value.to_owned())
}

fn validate_port_forward_snat_ipv4(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let address = value
        .parse::<std::net::Ipv4Addr>()
        .map_err(|_| "端口转发 SNAT 源地址必须是 IPv4 主机地址".to_string())?;
    if address.is_unspecified() || address.is_multicast() || address.is_loopback() {
        return Err("端口转发 SNAT 源地址不能是未指定、组播或回环地址".into());
    }
    Ok(Some(address.to_string()))
}

pub(super) fn node_token_from_headers(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all("x-pmman-node-token").iter();
    let token = values.next()?.to_str().ok()?;
    (values.next().is_none() && !token.is_empty() && token.len() <= 1024 && token.trim() == token)
        .then(|| token.to_owned())
}

fn stored_node_token(state: &AppState, token: String) -> String {
    if state.database.is_some() {
        node_token_hash(&token)
    } else {
        token
    }
}

pub(super) fn valid_node_token(node: &Node, token: &str) -> bool {
    if hashed_node_token(&node.node_token) {
        constant_time_eq(
            node.node_token.as_bytes(),
            node_token_hash(token).as_bytes(),
        )
    } else {
        constant_time_eq(node.node_token.as_bytes(), token.as_bytes())
    }
}

fn require_node(
    state: &AppState,
    headers: &HeaderMap,
    node_id: &str,
) -> Result<(bool, bool), StatusCode> {
    let token = node_token_from_headers(headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let nodes = state.nodes.read().expect("node registry poisoned");
    let node = nodes.get(node_id).ok_or(StatusCode::UNAUTHORIZED)?;
    // A disabled node may still heartbeat so it can receive revocations and
    // clean local peers. It is excluded from client selection by
    // `node_is_healthy`, and registration/resource download remain blocked.
    if node.registered && valid_node_token(node, &token) {
        Ok((node.enabled, node.network_override.is_some()))
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

/// Keep transient node failures small. Only actionable, authenticated
/// conflicts carry a public message. Credentials and internal errors never do.
pub(super) enum NodeRequestError {
    Status(StatusCode),
    Conflict(String),
}

impl From<StatusCode> for NodeRequestError {
    fn from(status: StatusCode) -> Self {
        Self::Status(status)
    }
}

impl IntoResponse for NodeRequestError {
    fn into_response(self) -> Response {
        match self {
            Self::Status(status) => status.into_response(),
            Self::Conflict(message) => release_error(StatusCode::CONFLICT, message).into_response(),
        }
    }
}

pub(super) async fn register_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut input): Json<NodeRegistrationRequest>,
) -> Result<Response, NodeRequestError> {
    let token = node_token_from_headers(&headers).ok_or(StatusCode::UNAUTHORIZED)?;
    if (input.node_id != "legacy" && !valid_node_id(&input.node_id))
        || input.name.trim().is_empty()
        || input.name.len() > 128
        || input.name.chars().any(char::is_control)
        || input
            .region
            .as_ref()
            .is_some_and(|v| v.len() > 128 || v.chars().any(char::is_control))
        || !valid_wireguard_endpoint(&input.wireguard_endpoint)
        || !valid_wireguard_endpoint(&input.probe_endpoint)
        || !endpoints_use_distinct_ports(&input.wireguard_endpoint, &input.probe_endpoint)
        || !valid_wireguard_key(&input.server_public_key)
        || input
            .route_table
            .as_deref()
            .is_some_and(|v| validate_route_table(v).is_err())
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let devices = state.devices.read().expect("device registry poisoned");
    let reservations = address_pools::GatewayReservations::read(&state);
    let mut nodes = state.nodes.write().expect("node registry poisoned");
    let existing = nodes
        .get(&input.node_id)
        .cloned()
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !existing.enabled || !valid_node_token(&existing, &token) {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let wireguard_interface =
        validate_optional_linux_interface(input.wireguard_interface.as_deref())
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .or(existing.wireguard_interface.clone());
    // A clean inventory from another link cannot prove that the previous
    // link has dropped its gateways.
    if existing.registered
        && existing.wireguard_interface.is_some()
        && existing.wireguard_interface != wireguard_interface
        && existing.reserved_gateways().next().is_some()
    {
        return Err(StatusCode::CONFLICT.into());
    }
    // A restarted node may still report its pre-update network. Only an
    // unconfigured node is authoritative for its own network.
    let (configured_network, gateway_transition) = if let Some(network) = &existing.network_override
    {
        // Legacy nodes pre-install bootstrap addresses even on a failed or
        // disabled registration. Also cover the first upgrade of such a node.
        // Version 1 waits for authorization, so future registrations must not
        // reserve a stale bootstrap address that has already been released.
        let legacy = input.gateway_protocol != GATEWAY_PROTOCOL
            || (existing.registered && existing.gateway_protocol == 0);
        // Upgrading agents never install the bootstrap. Allow removal of
        // a historical stale address even if it was prematurely reassigned.
        if input.gateway_protocol != GATEWAY_PROTOCOL {
            reservations
                .check(&devices, Some(&existing), &input.network)
                .map_err(|_| StatusCode::CONFLICT)?;
        }
        let transition = existing
            .plan_gateways(&devices, network, legacy.then_some(&input))
            .map_err(NodeRequestError::Conflict)?;
        (network.clone(), transition)
    } else {
        prepare_node_network(&mut input.network).map_err(|_| StatusCode::BAD_REQUEST)?;
        reservations
            .check(&devices, Some(&existing), &input.network)
            .map_err(|_| StatusCode::CONFLICT)?;
        let transition = existing
            .plan_gateways(&devices, &input.network, None)
            .map_err(NodeRequestError::Conflict)?;
        (input.network, transition)
    };
    let wireguard_endpoint = existing
        .wireguard_endpoint_override
        .clone()
        .unwrap_or_else(|| input.wireguard_endpoint.clone());
    let probe_endpoint = existing
        .probe_endpoint_override
        .clone()
        .unwrap_or_else(|| input.probe_endpoint.clone());
    if !endpoints_use_distinct_ports(&wireguard_endpoint, &probe_endpoint) {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let mut node = Node {
        rate_limit: existing.rate_limit,
        resource_version: existing.resource_version,
        desired_resource_version: existing.desired_resource_version,
        node_id: input.node_id.clone(),
        name: existing.name,
        wireguard_endpoint,
        probe_endpoint,
        network: configured_network,
        network_override: existing.network_override,
        gateway_protocol: input.gateway_protocol,
        gateway_transition,
        applied: Vec::new(),
        sync_errors: Vec::new(),
        applied_route_table: None,
        cleanup_ok: false,
        cleanup_only: false,
        port_forward_applied: Vec::new(),
        port_forward_errors: Vec::new(),
        region: existing.region_override.clone().or(input.region),
        // The node owns this identity.  The value reported during registration
        // must always win over any legacy administrator override persisted by
        // older releases; otherwise an innocent key rotation would make every
        // newly issued client configuration unusable.
        server_public_key: input.server_public_key,
        wireguard_interface,
        port_forward_snat_ipv4: existing.port_forward_snat_ipv4,
        route_table: existing.route_table,
        node_token: existing.node_token,
        // A re-registration can represent a restarted node with empty kernel state.
        last_seen_at: DateTime::UNIX_EPOCH,
        enabled: existing.enabled,
        connectable: existing.connectable,
        registered: true,
        wireguard_endpoint_override: existing.wireguard_endpoint_override,
        probe_endpoint_override: existing.probe_endpoint_override,
        region_override: existing.region_override,
        server_public_key_override: None,
    };
    node.invalidate_gateway_ack();
    let minimal = headers.get("prefer").is_some_and(|v| v == "return=minimal");
    let summary = (!minimal).then(|| node_summary(&node));
    let mut entries = state
        .node_access_entries
        .write()
        .expect("access entry registry poisoned");
    let mut next_entries = entries.clone();
    if !entries.values().any(|e| e.node_id == node.node_id) {
        let entry = default_access_entry(&node);
        next_entries.insert(entry.entry_id.clone(), entry);
    }
    let mut next = nodes.clone();
    next.insert(input.node_id, node);
    persist_enrollment(&state, &next, &next_entries)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    *nodes = next;
    *entries = next_entries;
    drop(entries);
    drop(nodes);
    drop(reservations);
    drop(devices);
    if let Some(summary) = summary {
        Ok(Json(summary).into_response())
    } else {
        Ok((
            StatusCode::NO_CONTENT,
            [("preference-applied", "return=minimal")],
        )
            .into_response())
    }
}

pub(super) fn valid_node_id(value: &str) -> bool {
    value != "legacy"
        && !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub(super) fn validate_node_network(network: &NodeNetworkConfig) -> Result<(), String> {
    pmman_protocol::dns::node_policy(network)?;
    if let Some(routes) = &network.ipv4_split_routes {
        if routes.len() > pmman_protocol::control::MAX_SPLIT_ROUTES_PER_FAMILY {
            return Err("IPv4 分流表过大".into());
        }
        for route in routes {
            parse_ipv4_cidr(route)?;
        }
    }
    if let Some(routes) = &network.ipv6_split_routes {
        if routes.len() > pmman_protocol::control::MAX_SPLIT_ROUTES_PER_FAMILY {
            return Err("IPv6 分流表过大".into());
        }
        for route in routes {
            parse_ipv6_cidr(route)?;
        }
    }
    if let Some(geosite) = &network.pmmandns_geosite {
        if geosite.version.trim().is_empty()
            || geosite.size == 0
            || geosite.sha256.len() != 64
            || !geosite.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || geosite.domestic.trim().is_empty()
            || geosite.foreign.trim().is_empty()
        {
            return Err("pmmandns geosite 配置无效".into());
        }
    }
    if let Some(gateway) = &network.gateway_ipv4 {
        validate_interface_cidr(gateway, false)?;
    }
    if let Some(gateway) = &network.gateway_ipv6 {
        validate_interface_cidr(gateway, true)?;
    }
    Ok(())
}

fn pmmandns_enabled(network: &NodeNetworkConfig) -> bool {
    network.managed_dns_enabled()
}

fn prepare_node_network(network: &mut NodeNetworkConfig) -> Result<(), String> {
    network.apply_managed_dns_defaults();
    validate_node_network(network)?;
    // Older nodes compare the textual upstream lists, including ports.
    pmman_protocol::dns::align_node_rule_upstreams(network)
}

fn validate_interface_cidr(value: &str, ipv6: bool) -> Result<(), String> {
    let (address, prefix) = value
        .split_once('/')
        .ok_or("节点 WireGuard 网关地址必须包含 CIDR 前缀")?;
    let ip = address
        .parse::<IpAddr>()
        .map_err(|_| "节点 WireGuard 网关地址无效")?;
    if ip.is_ipv6() != ipv6 || ip.is_unspecified() || ip.is_multicast() {
        return Err("节点 WireGuard 网关地址族错误或地址不可用于单播".into());
    }
    let max = if ipv6 { 128 } else { 32 };
    if !prefix.parse::<u8>().is_ok_and(|n| (1..=max).contains(&n)) {
        return Err(format!("节点 WireGuard 网关前缀必须在 1 到 {max} 之间"));
    }
    Ok(())
}

pub(super) fn valid_wireguard_endpoint(value: &str) -> bool {
    if let Ok(endpoint) = value.parse::<SocketAddr>() {
        return endpoint.port() != 0
            && !endpoint.ip().is_unspecified()
            && !endpoint.ip().is_multicast();
    }
    let Some((host, port)) = value.rsplit_once(':') else {
        return false;
    };
    if !port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|p| p > 0) {
        return false;
    }
    let hostname = host.strip_suffix('.').unwrap_or(host);
    !hostname.is_empty()
        && hostname.len() <= 253
        && !hostname.bytes().all(|b| b == b'.' || b.is_ascii_digit())
        && hostname.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub(super) fn endpoint_port(value: &str) -> Option<u16> {
    value
        .parse::<axum::http::uri::Authority>()
        .ok()
        .and_then(|authority| authority.port_u16())
}

pub(super) fn endpoints_use_distinct_ports(wireguard: &str, probe: &str) -> bool {
    endpoint_port(wireguard)
        .zip(endpoint_port(probe))
        .is_some_and(|(a, b)| a != b)
}

pub(super) fn valid_wireguard_key(value: &str) -> bool {
    // Canonical base64 encoding of a 32-byte key: 43 characters and one '='.
    value.len() == 44
        && value.ends_with('=')
        && value.as_bytes()[..43]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
        && value.as_bytes()[42].is_ascii()
        && b"AEIMQUYcgkosw048".contains(&value.as_bytes()[42])
        && value != "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
}

pub(super) fn persist_nodes(state: &AppState, nodes: &HashMap<String, Node>) -> Result<(), String> {
    if let Some(database) = &state.database {
        let payload = serde_json::to_string(nodes).map_err(|_| "节点记录编码失败".to_string())?;
        database.put_document("nodes", &payload)?;
        return Ok(());
    }
    let Some(path) = &state.node_store else {
        return Ok(());
    };
    let bytes = serde_json::to_vec(nodes).map_err(|_| "节点记录编码失败".to_string())?;
    atomic_write(path, &bytes, true)
        .map_err(|_| "节点接入记录保存失败，请检查主控存储路径和权限".into())
}

fn default_access_entry_id(node_id: &str) -> String {
    format!("{node_id}-default")
}

fn access_entry_record(entry: &NodeAccessEntry) -> db::NodeAccessEntryRecord {
    db::NodeAccessEntryRecord {
        entry_id: entry.entry_id.clone(),
        node_id: entry.node_id.clone(),
        name: entry.name.clone(),
        region: entry.region.clone(),
        wireguard_endpoint: entry.wireguard_endpoint.clone(),
        probe_endpoint: entry.probe_endpoint.clone(),
        probe_mode: entry.probe_mode.clone(),
        enabled: entry.enabled,
        sort_order: entry.sort_order,
        is_default: entry.is_default,
    }
}

fn access_entry_from_record(record: db::NodeAccessEntryRecord) -> NodeAccessEntry {
    NodeAccessEntry {
        entry_id: record.entry_id,
        node_id: record.node_id,
        name: record.name,
        region: record.region,
        wireguard_endpoint: record.wireguard_endpoint,
        probe_endpoint: record.probe_endpoint,
        probe_mode: record.probe_mode,
        enabled: record.enabled,
        sort_order: record.sort_order,
        is_default: record.is_default,
    }
}

pub(super) fn default_access_entry(node: &Node) -> NodeAccessEntry {
    NodeAccessEntry {
        entry_id: default_access_entry_id(&node.node_id),
        node_id: node.node_id.clone(),
        name: node.name.clone(),
        region: node.region.clone(),
        wireguard_endpoint: node.wireguard_endpoint.clone(),
        probe_endpoint: node.probe_endpoint.clone(),
        probe_mode: default_probe_mode(),
        enabled: node.enabled,
        sort_order: 0,
        is_default: true,
    }
}

pub(super) fn persist_node_access_entries(
    state: &AppState,
    entries: &HashMap<String, NodeAccessEntry>,
) -> Result<(), String> {
    if let Some(database) = &state.database {
        let records: Vec<_> = entries.values().map(access_entry_record).collect();
        database
            .on_transaction(move |tx| db::PgStore::replace_node_access_entries(tx, &records))?;
    }
    Ok(())
}

pub(super) fn persist_enrollment(
    state: &AppState,
    nodes: &HashMap<String, Node>,
    entries: &HashMap<String, NodeAccessEntry>,
) -> Result<(), String> {
    if let Some(database) = &state.database {
        let records: Vec<_> = entries.values().map(access_entry_record).collect();
        let payload = serde_json::to_string(nodes).map_err(|_| "节点记录编码失败")?;
        return database.on_transaction(move |tx| {
            db::PgStore::put_document_in(tx, "nodes", &payload)?;
            db::PgStore::replace_node_access_entries(tx, &records)
        });
    }
    persist_nodes(state, nodes)
}

pub(super) fn load_node_access_entries(state: &AppState) -> Result<(), String> {
    let nodes = state.nodes.read().expect("node registry poisoned").clone();
    let mut entries: HashMap<String, NodeAccessEntry> = if let Some(database) = &state.database {
        database
            .list_node_access_entries()?
            .into_iter()
            .map(access_entry_from_record)
            .map(|entry| (entry.entry_id.clone(), entry))
            .collect()
    } else {
        HashMap::new()
    };
    for node in nodes.values() {
        let has_entry = entries.values().any(|entry| entry.node_id == node.node_id);
        if !has_entry && !node.wireguard_endpoint.is_empty() && !node.probe_endpoint.is_empty() {
            let entry = default_access_entry(node);
            entries.insert(entry.entry_id.clone(), entry);
        }
    }
    // Repair legacy rows that predate the default-entry invariant. Keep the
    // first stable row as the fallback used by old clients.
    let node_ids: HashSet<String> = entries
        .values()
        .map(|entry| entry.node_id.clone())
        .collect();
    for node_id in node_ids {
        let mut ids: Vec<String> = entries
            .values()
            .filter(|entry| entry.node_id == node_id)
            .map(|entry| entry.entry_id.clone())
            .collect();
        ids.sort();
        let default_id = entries
            .values()
            .find(|entry| entry.node_id == node_id && entry.is_default)
            .map(|entry| entry.entry_id.clone())
            .or_else(|| ids.first().cloned());
        for id in ids {
            if let Some(entry) = entries.get_mut(&id) {
                entry.is_default = Some(id.clone()) == default_id;
            }
        }
    }
    for entry in entries.values_mut() {
        let Some(mode) = normalize_probe_mode(&entry.probe_mode) else {
            return Err("接入入口记录包含无效的延迟探测方式".into());
        };
        entry.probe_mode = mode;
    }
    if entries.values().any(|entry| {
        !valid_wireguard_endpoint(&entry.wireguard_endpoint)
            || !valid_wireguard_endpoint(&entry.probe_endpoint)
            || !endpoints_use_distinct_ports(&entry.wireguard_endpoint, &entry.probe_endpoint)
    }) {
        return Err("接入入口记录包含无效或冲突的地址".into());
    }
    persist_node_access_entries(state, &entries)?;
    *state
        .node_access_entries
        .write()
        .expect("access entry registry poisoned") = entries;
    Ok(())
}

pub(super) async fn admin_node_bird_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<NodeBirdConfigResponse>, StatusCode> {
    require_admin(&state, &headers)?;
    let node = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .get(&node_id)
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(node_bird_config(&node)))
}

pub(super) fn pending_node(
    mut input: NodeEnrollmentRequest,
    token: String,
) -> Result<Node, String> {
    if !valid_node_id(&input.node_id)
        || input.name.trim().is_empty()
        || input.name.len() > 128
        || input.name.chars().any(char::is_control)
        || input
            .region
            .as_ref()
            .is_some_and(|v| v.len() > 128 || v.chars().any(char::is_control))
    {
        return Err(
            "节点 ID 仅允许字母、数字、短横线和下划线（1–64 位，legacy 为保留名称），名称和区域最长 128 位".into(),
        );
    }
    prepare_node_network(&mut input.network)?;
    let route_table = input
        .route_table
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(validate_route_table)
        .transpose()?;
    let wireguard_interface =
        validate_optional_linux_interface(input.wireguard_interface.as_deref())?;
    Ok(Node {
        rate_limit: NodeRateLimit::default(),
        resource_version: None,
        desired_resource_version: None,
        node_id: input.node_id,
        name: input.name.trim().into(),
        region: input.region,
        wireguard_endpoint: String::new(),
        probe_endpoint: String::new(),
        network: input.network,
        network_override: None,
        gateway_protocol: 0,
        gateway_transition: None,
        applied: Vec::new(),
        sync_errors: Vec::new(),
        applied_route_table: None,
        cleanup_ok: false,
        cleanup_only: false,
        port_forward_applied: Vec::new(),
        port_forward_errors: Vec::new(),
        server_public_key: String::new(),
        wireguard_interface,
        port_forward_snat_ipv4: None,
        route_table,
        node_token: token,
        last_seen_at: DateTime::UNIX_EPOCH,
        enabled: true,
        connectable: input.connectable,
        registered: false,
        wireguard_endpoint_override: None,
        probe_endpoint_override: None,
        region_override: None,
        server_public_key_override: None,
    })
}

pub(super) async fn enroll_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<NodeEnrollmentRequest>,
) -> Result<Json<NodeEnrollmentResponse>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|s| {
        (
            s,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let mut node = pending_node(input, stored_node_token(&state, token.clone()))
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    if node.network != NodeNetworkConfig::default() {
        node.network_override = Some(node.network.clone());
    }
    let devices = state.devices.read().expect("device registry poisoned");
    let reservations = address_pools::GatewayReservations::read(&state);
    let mut nodes = state.nodes.write().expect("node registry poisoned");
    if nodes.contains_key(&node.node_id)
        || nodes.contains_key(&default_access_entry_id(&node.node_id))
        || state
            .node_access_entries
            .read()
            .expect("access entry registry poisoned")
            .contains_key(&node.node_id)
    {
        return Err((
            StatusCode::CONFLICT,
            Json(ErrorResponse {
                error: "节点 ID 已存在".into(),
            }),
        ));
    }
    reservations
        .check(&devices, None, &node.network)
        .map_err(|error| release_error(StatusCode::CONFLICT, error))?;
    let response = NodeEnrollmentResponse {
        node: node_summary(&node),
        node_token: token,
    };
    let mut next = nodes.clone();
    next.insert(node.node_id.clone(), node);
    persist_nodes(&state, &next).map_err(server_error)?;
    *nodes = next;
    Ok(Json(response))
}

pub(super) async fn cancel_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|s| {
        (
            s,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    let mut nodes = state.nodes.write().expect("node registry poisoned");
    let node = nodes.get(&node_id).ok_or((
        StatusCode::NOT_FOUND,
        Json(ErrorResponse {
            error: "节点不存在".into(),
        }),
    ))?;
    if node.registered {
        return Err((
            StatusCode::CONFLICT,
            Json(ErrorResponse {
                error: "已注册节点请使用停用功能，取消接入仅适用于待接入节点".into(),
            }),
        ));
    }
    let mut next = nodes.clone();
    next.remove(&node_id);
    let mut entries = state
        .node_access_entries
        .write()
        .expect("access entry registry poisoned");
    let mut next_entries = entries.clone();
    next_entries.retain(|_, entry| entry.node_id != node_id);
    persist_enrollment(&state, &next, &next_entries).map_err(server_error)?;
    *nodes = next;
    *entries = next_entries;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn list_client_nodes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<(HeaderMap, Json<Vec<ClientNodeEntrySummary>>), StatusCode> {
    let caller = authenticate(&state, &headers)?;
    let compact = compact_requested(&headers);
    let physical_nodes = state.nodes.read().expect("node registry poisoned");
    let entries = state
        .node_access_entries
        .read()
        .expect("access entry registry poisoned");
    let mut grouped: HashMap<&str, Vec<NodeAccessEntry>> = HashMap::new();
    for entry in entries.values() {
        // An explicit set with no enabled entries is different from a legacy
        // physical node with no set, for which we supply the default entry.
        let group = grouped.entry(&entry.node_id).or_default();
        if entry.enabled {
            group.push(entry.clone());
        }
    }
    let mut result = Vec::new();
    for node in physical_nodes
        .values()
        .filter(|node| node_is_connectable(node))
    {
        let selected = grouped.remove(node.node_id.as_str()).unwrap_or_else(|| {
            if node.wireguard_endpoint.is_empty() || node.probe_endpoint.is_empty() {
                Vec::new()
            } else {
                vec![default_access_entry(node)]
            }
        });
        for entry in selected {
            result.push(ClientNodeEntrySummary {
                entry_id: entry.entry_id.clone(),
                // Compatibility alias: new clients use entry_id, old clients
                // send node_id and are resolved to this node's default entry.
                node_id: entry.entry_id,
                physical_node_id: node.node_id.clone(),
                name: entry.name,
                region: entry.region,
                wireguard_endpoint: entry.wireguard_endpoint,
                probe_endpoint: entry.probe_endpoint,
                probe_mode: entry.probe_mode,
                healthy: true,
                node_healthy: true,
                latency_ms: None,
                sort_order: entry.sort_order,
                rate_limit: node.rate_limit,
                server_public_key: node.server_public_key.clone(),
                wireguard_interface: node.wireguard_interface.clone(),
                route_table: node.route_table.clone(),
                enabled: node.enabled,
                connectable: node.connectable,
                last_seen_at: node.last_seen_at,
                registered: node.registered,
                resource_version: node.resource_version.clone(),
                desired_resource_version: node.desired_resource_version.clone(),
                network: (!compact).then(|| node_network(node)),
            });
        }
    }
    drop(grouped);
    drop(entries);
    drop(physical_nodes);
    result.sort_by(|left, right| {
        left.region
            .cmp(&right.region)
            .then(left.entry_id.cmp(&right.entry_id))
    });
    let modes = pmman_protocol::control::TrafficGrants {
        ipv4_global: caller.allow_ipv4_global,
        ipv6_global: caller.allow_ipv6_global,
        ipv4_split: caller.allow_ipv4_split,
        ipv6_split: caller.allow_ipv6_split,
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        pmman_protocol::control::MODES_HEADER,
        header::HeaderValue::from_str(&modes.to_header())
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    );
    Ok((headers, Json(result)))
}

pub(super) async fn node_heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<NodeHeartbeatResponse>, NodeRequestError> {
    let (source_enabled, managed_network) = require_node(&state, &headers, &node_id)?;
    let mut input: NodeHeartbeatRequest = if body.is_empty() {
        NodeHeartbeatRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?
    };
    // A disabled node that restarted offline can still finish withdrawals.
    // Never turn a cleanup acknowledgement into an active synchronization,
    // even if the operator re-enables the node while it is in flight.
    if input.cleanup_only
        && (!input.cleanup_ok
            || !input.applied.is_empty()
            || !input.errors.is_empty()
            || !input.applied_port_forwards.is_empty()
            || !input.port_forward_errors.is_empty())
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let cleanup_only = !source_enabled || input.cleanup_only;
    if cleanup_only || managed_network {
        input.network = None;
    } else if let Some(network) = &mut input.network {
        prepare_node_network(network).map_err(|_| StatusCode::BAD_REQUEST)?;
    }
    if input
        .route_table
        .as_deref()
        .is_some_and(|table| validate_route_table(table).is_err())
        || input
            .resource_version
            .as_ref()
            .is_some_and(|value| value.len() > 128 || value.chars().any(char::is_control))
        || input
            .port_forward_errors
            .iter()
            .any(|error| error.error.len() > 4096)
        || input.errors.iter().any(|error| error.error.len() > 4096)
        || input
            .released_forward_ids
            .iter()
            .any(|id| id.is_empty() || id.len() > 256)
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    if cleanup_only {
        input.applied_port_forwards.clear();
        input.port_forward_errors.clear();
    }
    let mut reports = HashSet::new();
    if input
        .applied_port_forwards
        .iter()
        .map(|a| (&a.forward_id, a.config_version))
        .chain(
            input
                .port_forward_errors
                .iter()
                .map(|e| (&e.forward_id, e.config_version)),
        )
        .any(|(id, v)| {
            id.is_empty() || id.len() > 256 || v == 0 || v > i64::MAX as u64 || !reports.insert(id)
        })
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    state
        .port_forward_store
        .reconcile(
            &node_id,
            &input.released_forward_ids,
            &input.applied_port_forwards,
            &input.port_forward_errors,
        )
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    lifecycle::confirm_orphans(&state, &node_id, &input.released_forward_ids);
    address_pools::acknowledge_forward_cleanup(&state, &node_id, &input.released_forward_ids)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    expire_client_leases(&state, Utc::now()).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    user_deletion::confirm_device_cleanup(&state, &node_id, &input)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    // Take one coherent device/node snapshot, in the same order as disable
    // and connect. Never build a reply from several independently read nodes.
    let devices = state.devices.read().expect("device registry poisoned");
    let (
        enabled,
        route_table,
        port_forward_snat_ipv4,
        mut network,
        desired_resource_version,
        gateway_transition,
    ) = {
        let reservations = input
            .network
            .as_ref()
            .map(|_| address_pools::GatewayReservations::read(&state));
        let mut nodes = state.nodes.write().expect("node registry poisoned");
        let node = nodes.get(&node_id).ok_or(StatusCode::UNAUTHORIZED)?;
        let enabled = node.enabled && !cleanup_only;
        let confirmed = enabled && node.confirms_gateway(&input);
        let changed = input
            .network
            .zip(reservations.as_ref())
            .filter(|(network, _)| {
                enabled && node.network_override.is_none() && &node.network != network
            });
        if confirmed || changed.is_some() {
            // Neither a failed write nor an ACK for the previous desired
            // snapshot may release an address. Normal polls never write.
            let mut next = nodes.clone();
            let updated = next.get_mut(&node_id).expect("node disappeared");
            if let Some((network, reservations)) = changed {
                reservations
                    .check(&devices, Some(node), &network)
                    .map_err(|_| StatusCode::CONFLICT)?;
                updated.gateway_transition = node
                    .plan_gateways(&devices, &network, None)
                    .map_err(NodeRequestError::Conflict)?;
                updated.network = network;
            } else {
                updated.gateway_transition = None;
            }
            persist_nodes(&state, &next).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            *nodes = next;
        }
        let node = nodes.get_mut(&node_id).expect("node disappeared");
        node.last_seen_at = Utc::now();
        node.applied = input.applied;
        node.sync_errors = input.errors;
        node.applied_route_table = input.route_table;
        node.cleanup_ok = input.cleanup_ok;
        node.cleanup_only = !enabled;
        node.port_forward_applied = input.applied_port_forwards;
        node.port_forward_errors = input.port_forward_errors;
        if enabled {
            node.resource_version = input.resource_version;
        }
        (
            enabled,
            node.route_table.clone(),
            node.port_forward_snat_ipv4.clone(),
            if enabled {
                network_view(node, compact_requested(&headers))
            } else {
                NodeNetworkConfig::default()
            },
            node.desired_resource_version.clone(),
            node.gateway_transition.clone().filter(|_| enabled),
        )
    };
    let revoked = devices
        .values()
        .filter(|device| {
            device.belongs_to_node(&node_id)
                && !matches!(device.status.as_str(), "active" | "released")
        })
        .map(|device| NodePeer {
            device_id: device.device_id,
            public_key: device.public_key.clone(),
            ipv4: device.ipv4.clone(),
            ipv6: device.ipv6.clone(),
        })
        .collect();
    let active = devices
        .values()
        .filter(|device| enabled && device.belongs_to_node(&node_id) && device.status == "active")
        .map(|device| ActiveNodePeer {
            device_id: device.device_id,
            public_key: device.public_key.clone(),
            ipv4: device.ipv4.clone(),
            ipv6: device.ipv6.clone(),
            config_version: device.config_version,
        })
        .collect();
    drop(devices);
    let geosite = if network.pmmandns_geosite_enabled {
        match current_geosite(&state) {
            Ok(Some((manifest, _))) => {
                let config = geosite_config(&manifest);
                network.pmmandns_geosite = Some(config.clone());
                Some(config)
            }
            Ok(None) => None,
            Err(_) => {
                eprintln!("{}", serde_json::json!({"event":"geosite_unavailable"}));
                None
            }
        }
    } else {
        None
    };
    let release = if enabled && desired_resource_version.is_some() {
        match current_node_release(&state) {
            Ok(release) => {
                release.filter(|r| desired_resource_version.as_deref() == Some(r.version.as_str()))
            }
            Err(_) => {
                eprintln!(
                    "{}",
                    serde_json::json!({"event":"node_resource_unavailable"})
                );
                None
            }
        }
    } else {
        None
    };
    let (port_forwards, revoked_forwards) = state
        .port_forward_store
        .desired(&node_id)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut revoked_forward_ids: Vec<_> = revoked_forwards
        .into_iter()
        .chain(address_pools::pending_forward_cleanup(&state, &node_id))
        .collect();
    revoked_forward_ids.sort();
    revoked_forward_ids.dedup();
    Ok(Json(NodeHeartbeatResponse {
        cleanup_only: !enabled,
        gateway_transition,
        relay_peers: if enabled {
            p2p::relay_peers(&state)
        } else {
            vec![]
        },
        revoked,
        active,
        route_table: route_table.filter(|_| enabled),
        network,
        release,
        geosite,
        port_forwards: if enabled { port_forwards } else { vec![] },
        revoked_forward_ids,
        port_forward_snat_ipv4: port_forward_snat_ipv4.filter(|_| enabled),
    }))
}

pub(super) async fn list_nodes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<NodeSummary>>, StatusCode> {
    require_admin(&state, &headers)?;
    let mut nodes: Vec<_> = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .values()
        .map(node_summary)
        .collect();
    nodes.sort_by(|left, right| left.node_id.cmp(&right.node_id));
    Ok(Json(nodes))
}

fn validate_access_entry_request(input: &NodeAccessEntryRequest) -> Result<(), String> {
    if input.name.trim().is_empty()
        || input.name.len() > 128
        || input.name.chars().any(char::is_control)
    {
        return Err("入口名称不能为空且最多 128 个字符".into());
    }
    if input
        .region
        .as_ref()
        .is_some_and(|value| value.len() > 128 || value.chars().any(char::is_control))
    {
        return Err("入口区域最多 128 个字符".into());
    }
    if !valid_wireguard_endpoint(input.wireguard_endpoint.trim())
        || !valid_wireguard_endpoint(input.probe_endpoint.trim())
    {
        return Err("WireGuard 和探测地址必须是 host:port 或 [IPv6]:port".into());
    }
    if !endpoints_use_distinct_ports(input.wireguard_endpoint.trim(), input.probe_endpoint.trim()) {
        return Err("WireGuard 公网端口和探测端口必须不同".into());
    }
    if !matches!(
        input.probe_mode.trim().to_ascii_lowercase().as_str(),
        "udp" | "icmp"
    ) {
        return Err("延迟探测方式只能是 udp 或 icmp".into());
    }
    Ok(())
}

pub(super) async fn list_node_access_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<Vec<NodeAccessEntry>>, StatusCode> {
    require_admin(&state, &headers)?;
    let node = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .get(&node_id)
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)?;
    let mut entries = access_entries_for_node(&state, &node);
    entries.sort_by_key(|entry| (entry.sort_order, entry.entry_id.clone()));
    Ok(Json(entries))
}

pub(super) async fn create_node_access_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    Json(input): Json<NodeAccessEntryRequest>,
) -> Result<Json<NodeAccessEntry>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    validate_access_entry_request(&input)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    let nodes = state.nodes.read().expect("node registry poisoned");
    nodes.get(&node_id).ok_or((
        StatusCode::NOT_FOUND,
        Json(ErrorResponse {
            error: "节点不存在".into(),
        }),
    ))?;
    let mut entries = state
        .node_access_entries
        .write()
        .expect("access entry registry poisoned");
    let mut next = entries.clone();
    if input.is_default {
        for entry in next.values_mut().filter(|entry| entry.node_id == node_id) {
            entry.is_default = false;
        }
    }
    let entry = NodeAccessEntry {
        entry_id: format!("{}-{}", node_id, Uuid::new_v4().simple()),
        node_id: node_id.clone(),
        name: input.name.trim().to_owned(),
        region: input
            .region
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty()),
        wireguard_endpoint: input.wireguard_endpoint.trim().to_owned(),
        probe_endpoint: input.probe_endpoint.trim().to_owned(),
        probe_mode: input.probe_mode.trim().to_ascii_lowercase(),
        enabled: input.enabled,
        sort_order: input.sort_order,
        is_default: input.is_default || !next.values().any(|e| e.node_id == node_id),
    };
    next.insert(entry.entry_id.clone(), entry.clone());
    persist_node_access_entries(&state, &next).map_err(server_error)?;
    *entries = next;
    Ok(Json(entry))
}

pub(super) async fn update_node_access_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((node_id, entry_id)): Path<(String, String)>,
    Json(input): Json<NodeAccessEntryRequest>,
) -> Result<Json<NodeAccessEntry>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    validate_access_entry_request(&input)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    let mut entries = state
        .node_access_entries
        .write()
        .expect("access entry registry poisoned");
    let mut next = entries.clone();
    let current = next.get(&entry_id).cloned().ok_or((
        StatusCode::NOT_FOUND,
        Json(ErrorResponse {
            error: "接入入口不存在".into(),
        }),
    ))?;
    if current.node_id != node_id {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "接入入口不存在".into(),
            }),
        ));
    }
    if input.is_default {
        for entry in next.values_mut().filter(|entry| entry.node_id == node_id) {
            entry.is_default = false;
        }
    }
    let updated = NodeAccessEntry {
        entry_id: entry_id.clone(),
        node_id,
        name: input.name.trim().to_owned(),
        region: input
            .region
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty()),
        wireguard_endpoint: input.wireguard_endpoint.trim().to_owned(),
        probe_endpoint: input.probe_endpoint.trim().to_owned(),
        probe_mode: input.probe_mode.trim().to_ascii_lowercase(),
        enabled: input.enabled,
        sort_order: input.sort_order,
        is_default: input.is_default || current.is_default,
    };
    next.insert(entry_id, updated.clone());
    persist_node_access_entries(&state, &next).map_err(server_error)?;
    *entries = next;
    Ok(Json(updated))
}

pub(super) async fn delete_node_access_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((node_id, entry_id)): Path<(String, String)>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    let devices = state.devices.read().expect("device registry poisoned");
    let mut entries = state
        .node_access_entries
        .write()
        .expect("access entry registry poisoned");
    let entry = entries
        .get(&entry_id)
        .filter(|entry| entry.node_id == node_id)
        .cloned()
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "接入入口不存在".into(),
            }),
        ))?;
    if entry.is_default {
        return Err((
            StatusCode::CONFLICT,
            Json(ErrorResponse {
                error: "默认入口不能删除，请先设置其他默认入口".into(),
            }),
        ));
    }
    if devices
        .values()
        .any(|device| device.status == "active" && device.entry_id.as_deref() == Some(&entry_id))
    {
        return Err((
            StatusCode::CONFLICT,
            Json(ErrorResponse {
                error: "入口仍被活动设备使用，请先撤销连接".into(),
            }),
        ));
    }
    let mut next = entries.clone();
    next.remove(&entry_id);
    persist_node_access_entries(&state, &next).map_err(server_error)?;
    *entries = next;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn update_node_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    Json(mut input): Json<NodeSettingsRequest>,
) -> Result<Json<NodeSummary>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    if let Some(limit) = input.rate_limit {
        limit
            .validate()
            .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    }
    let route_table = input
        .route_table
        .map(|value| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(validate_route_table)
                .transpose()
        })
        .transpose()
        .map_err(|error| release_error(StatusCode::BAD_REQUEST, error))?;
    let name = input
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if input.name.is_some_and(|value| {
        value.trim().is_empty() || value.len() > 128 || value.chars().any(char::is_control)
    }) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "节点名称不能为空且最多 128 个字符".into(),
            }),
        ));
    }
    if input
        .region
        .as_deref()
        .is_some_and(|value| value.len() > 128 || value.chars().any(char::is_control))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "节点区域最多 128 个字符".into(),
            }),
        ));
    }
    if input
        .wireguard_endpoint
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty() && !valid_wireguard_endpoint(value.trim()))
        || input.probe_endpoint.as_deref().is_some_and(|value| {
            !value.trim().is_empty() && !valid_wireguard_endpoint(value.trim())
        })
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "WireGuard 和 UDP 探测地址必须是 host:port 或 [IPv6]:port".into(),
            }),
        ));
    }
    if let Some(network) = &mut input.network {
        prepare_node_network(network)
            .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    }
    let snat_ipv4_update = input
        .port_forward_snat_ipv4
        .map(|value| validate_port_forward_snat_ipv4(Some(&value)))
        .transpose()
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    // Connection install checks and forwarding allocation take devices before
    // nodes. Never wait for devices while retaining a node write lock.
    let mut devices = state.devices.write().expect("device registry poisoned");
    let reservations = address_pools::GatewayReservations::read(&state);
    let mut nodes = state.nodes.write().expect("node registry poisoned");
    let mut next = nodes.clone();
    let Some(node) = next.get_mut(&node_id) else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "节点不存在".into(),
            }),
        ));
    };
    // Optional compare-and-set for an online bandwidth test. Check after
    // taking the same write lock that publishes the new node snapshot.
    let mut prior = headers.get_all("x-pmman-expected-node-rate").iter();
    if let Some(value) = prior.next() {
        let current = format!(
            "{}:{}",
            node.rate_limit.upload_mbps, node.rate_limit.download_mbps
        );
        if prior.next().is_some()
            || !node.enabled
            || !input.enabled
            || input.rate_limit.is_none()
            || value.as_bytes() != current.as_bytes()
        {
            return Err(release_error(
                StatusCode::PRECONDITION_FAILED,
                "节点限速或启用状态已变更，请刷新后重试",
            ));
        }
    }
    let effective_wireguard_endpoint = input
        .wireguard_endpoint
        .as_deref()
        .map(str::trim)
        .unwrap_or(node.wireguard_endpoint.as_str());
    let effective_probe_endpoint = input
        .probe_endpoint
        .as_deref()
        .map(str::trim)
        .unwrap_or(node.probe_endpoint.as_str());
    if (node.registered
        || !effective_wireguard_endpoint.is_empty()
        || !effective_probe_endpoint.is_empty())
        && !endpoints_use_distinct_ports(effective_wireguard_endpoint, effective_probe_endpoint)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "WireGuard 公网端口和 UDP 探测端口必须不同；两个服务不能监听同一个 UDP 端口"
                    .into(),
            }),
        ));
    }
    if let Some(name) = name {
        node.name = name;
    }
    if let Some(region) = input.region {
        node.region_override = Some(region.trim().to_owned());
        node.region = node.region_override.clone();
    }
    if let Some(endpoint) = input.wireguard_endpoint.filter(|s| !s.trim().is_empty()) {
        let endpoint = endpoint.trim().to_owned();
        node.wireguard_endpoint_override = Some(endpoint.clone());
        node.wireguard_endpoint = endpoint;
    }
    if let Some(endpoint) = input.probe_endpoint.filter(|s| !s.trim().is_empty()) {
        let endpoint = endpoint.trim().to_owned();
        node.probe_endpoint_override = Some(endpoint.clone());
        node.probe_endpoint = endpoint;
    }
    if let Some(network) = input.network {
        reservations
            .check(&devices, Some(node), &network)
            .map_err(|error| release_error(StatusCode::CONFLICT, error))?;
        node.gateway_transition = node
            .plan_gateways(&devices, &network, None)
            .map_err(|error| release_error(StatusCode::CONFLICT, error))?;
        node.network = network.clone();
        node.network_override = Some(network);
    }
    if let Some(address) = snat_ipv4_update {
        node.port_forward_snat_ipv4 = address;
    }
    if let Some(route_table) = route_table {
        node.route_table = route_table;
    }
    if let Some(limit) = input.rate_limit {
        node.rate_limit = limit;
    }
    let was_enabled = node.enabled;
    let was_connectable = node.connectable;
    node.enabled = input.enabled;
    if was_enabled != node.enabled {
        node.invalidate_gateway_ack();
        node.last_seen_at = DateTime::UNIX_EPOCH;
    }
    if let Some(connectable) = input.connectable {
        if !was_connectable && connectable && node.gateway_transition.is_some() {
            return Err(release_error(
                StatusCode::CONFLICT,
                node.gateway_wait_message(),
            ));
        }
        node.connectable = connectable;
    }
    let node_id = node.node_id.clone();
    let summary = node_summary(node);
    let mut next_devices = devices.clone();
    let mut revoked = Vec::new();
    if was_enabled && (!input.enabled || (was_connectable && !node.connectable)) {
        for device in next_devices
            .values_mut()
            .filter(|d| d.belongs_to_node(&node_id) && d.status == "active")
        {
            device.status = "revoked".into();
            device.last_seen_at = Utc::now();
            revoked.push(device.device_id);
        }
    }
    if !input.enabled || !revoked.is_empty() {
        let mut change = lifecycle::Revocation::new(&next_devices, revoked);
        change.nodes = Some(&next);
        change.disabled_node = (!input.enabled).then_some(node_id.as_str());
        change.commit(&state).map_err(server_error)?;
    } else {
        persist_nodes(&state, &next).map_err(server_error)?;
    }
    *devices = next_devices;
    *nodes = next;
    Ok(Json(summary))
}

pub(super) async fn update_node_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    Json(input): Json<NodeReleaseRequest>,
) -> Result<Json<NodeSummary>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    let release = current_node_release(&state).map_err(server_error)?.ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        Json(ErrorResponse {
            error: "主控尚未发布节点资源，请先发布 pmman-node 资源".into(),
        }),
    ))?;
    let version = input.version.unwrap_or_else(|| release.version.clone());
    if version != release.version {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "请求的节点资源版本不存在".into(),
            }),
        ));
    }
    let mut nodes = state.nodes.write().expect("node registry poisoned");
    let mut next = nodes.clone();
    let Some(node) = next.get_mut(&node_id) else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "节点不存在".into(),
            }),
        ));
    };
    node.desired_resource_version = Some(version);
    persist_nodes(&state, &next).map_err(server_error)?;
    *nodes = next;
    let node = nodes.get(&node_id).expect("node disappeared");
    Ok(Json(node_summary(node)))
}

pub(super) fn load_node_registry(state: &AppState) -> Result<(), String> {
    let mut nodes: HashMap<String, Node> = if let Some(database) = &state.database {
        database
            .get_document("nodes")?
            .map(|payload| serde_json::from_str(&payload).map_err(|_| "节点记录格式错误"))
            .transpose()?
            .unwrap_or_default()
    } else {
        match &state.node_store {
            Some(path) if path.exists() => {
                serde_json::from_slice(&fs::read(path).map_err(|_| "无法读取节点记录")?)
                    .map_err(|_| "节点记录格式错误")?
            }
            _ => HashMap::new(),
        }
    };
    // A stored timestamp is never proof that a process is online after restart.
    let published_version = current_node_release(state)
        .ok()
        .flatten()
        .map(|release| release.version);
    for node in nodes.values_mut() {
        if state.database.is_some() && !hashed_node_token(&node.node_token) {
            node.node_token = node_token_hash(&node.node_token);
        }
        let repaired = node.network.apply_managed_dns_defaults();
        let repaired_override = node
            .network_override
            .as_mut()
            .is_some_and(NodeNetworkConfig::apply_managed_dns_defaults);
        if repaired || repaired_override {
            println!(
                "node {}: generated missing managed DNS upstream defaults",
                node.node_id
            );
        }
        node.last_seen_at = DateTime::UNIX_EPOCH;
        // A deployment replaces the single active resource. Do not preserve
        // an update target that no longer exists in the master resource store.
        if published_version.is_some()
            && node
                .desired_resource_version
                .as_ref()
                .is_some_and(|version| Some(version) != published_version.as_ref())
        {
            node.desired_resource_version = None;
        }
    }
    persist_nodes(state, &nodes)?;
    *state.nodes.write().expect("node registry poisoned") = nodes;
    Ok(())
}

/// Bootstrap additions must see the restored leases, mixed-family policies
/// and outstanding withdrawals, just like an administrator enrollment.
pub(super) fn load_node_bootstrap(state: &AppState) -> Result<(), String> {
    if let Ok(path) = env::var("PMMAN_NODE_BOOTSTRAP_FILE") {
        #[derive(Deserialize)]
        struct Seed {
            #[serde(flatten)]
            input: NodeEnrollmentRequest,
            node_token: String,
        }
        let seeds: Vec<Seed> =
            serde_json::from_slice(&fs::read(path).map_err(|_| "无法读取节点初始化配置")?)
                .map_err(|_| "节点初始化配置格式错误")?;
        let devices = state.devices.read().expect("device registry poisoned");
        let reservations = address_pools::GatewayReservations::read(state);
        let mut nodes = state.nodes.write().expect("node registry poisoned");
        let mut next = nodes.clone();
        for seed in seeds {
            if seed.node_token.len() < 24 {
                return Err("节点初始化凭据至少 24 位".into());
            }
            if !next.contains_key(&seed.input.node_id) {
                let node = pending_node(seed.input, stored_node_token(state, seed.node_token))?;
                reservations.check(&devices, None, &node.network)?;
                next.insert(node.node_id.clone(), node);
            }
        }
        if next.len() != nodes.len() {
            persist_nodes(state, &next)?;
            *nodes = next;
        }
    }
    Ok(())
}
