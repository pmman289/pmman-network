//! Outbound requests to one authenticated master origin. Sharing the agent
//! permits TLS reuse across polls. Redirects cannot relay a node credential.
use super::{
    network_config, Duration, NodeConfig, NodeHeartbeatRequest, NodeHeartbeatResponse,
    NodeRegistration,
};
use std::sync::OnceLock;

pub(super) fn register_with_master(config: &NodeConfig) -> Result<(), String> {
    let response = master_agent()
        .post(format!("{}/v1/nodes/register", config.master_url))
        .header("X-PMMAN-NODE-TOKEN", &config.node_token)
        .send_json(NodeRegistration {
            node_id: &config.node_id,
            name: &config.name,
            probe_endpoint: &config.probe_endpoint,
            network: network_config(config)?,
            wireguard_endpoint: &config.wireguard_endpoint,
            region: &config.region,
            server_public_key: &config.server_public_key,
            route_table: &config.route_table,
            wireguard_interface: &config.interface,
        })
        .map_err(|e| format!("node registration failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("registration returned HTTP {}", response.status()));
    }
    response
        .into_body()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map(|_| ())
        .map_err(|e| format!("registration response failed: {e}"))
}

pub(super) fn heartbeat(
    config: &NodeConfig,
    report: &NodeHeartbeatRequest,
) -> Result<NodeHeartbeatResponse, String> {
    let response = master_agent()
        .post(format!(
            "{}/v1/nodes/{}/heartbeat",
            config.master_url, config.node_id
        ))
        .header("X-PMMAN-NODE-TOKEN", &config.node_token)
        .send_json(report)
        .map_err(|e| format!("heartbeat failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("heartbeat returned HTTP {}", response.status()));
    }
    response
        .into_body()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_json()
        .map_err(|_| "invalid master heartbeat response".to_owned())
}

pub(super) fn master_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(3)))
            .timeout_send_request(Some(Duration::from_secs(3)))
            .timeout_send_body(Some(Duration::from_secs(3)))
            .timeout_recv_response(Some(Duration::from_secs(3)))
            .timeout_recv_body(Some(Duration::from_secs(3)))
            .build()
            .into()
    })
}

pub(super) fn resource_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(300)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_send_request(Some(Duration::from_secs(10)))
        .timeout_send_body(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(180)))
        .build()
        .into()
}
