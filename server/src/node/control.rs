//! Outbound requests to one authenticated master origin. Sharing the agent
//! permits TLS reuse across polls. Redirects cannot relay a node credential.
use super::{
    accept_heartbeat, cleanup_report, network_config, Duration, Instant, NodeConfig,
    NodeHeartbeatRequest, NodeHeartbeatResponse, NodeRegistration, NodeRelease, NodeState,
    RelayRegistry, RwLock,
};
use std::sync::OnceLock;

pub(super) enum PollResult {
    Authorized {
        received: Instant,
        desired: Option<NodeRelease>,
    },
    CleanupOnly,
}

pub(super) struct MasterSync<'a> {
    config: &'a NodeConfig,
    registration: Vec<u8>,
    registered: bool,
}

impl<'a> MasterSync<'a> {
    pub(super) fn new(config: &'a NodeConfig) -> Result<Self, String> {
        // Registration describes the immutable bootstrap, including file-backed
        // routes and rules. Never mix a live gateway override with bootstrap DNS.
        let registration = serde_json::to_vec(&NodeRegistration {
            gateway_protocol: super::GATEWAY_PROTOCOL,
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
        .map_err(|_| "cannot encode node registration")?;
        if registration.len() > pmman_protocol::control::MAX_NODE_CONFIG_BYTES {
            return Err("combined node registration exceeds the 16 MiB master limit".into());
        }
        Ok(Self {
            config,
            registration,
            registered: false,
        })
    }

    pub(super) fn registered(&self) -> bool {
        self.registered
    }

    fn register(&self) -> Result<bool, String> {
        let response = match master_agent()
            .post(format!("{}/v1/nodes/register", self.config.master_url))
            .header("X-PMMAN-NODE-TOKEN", &self.config.node_token)
            .header("Prefer", "return=minimal")
            .header("Content-Type", "application/json")
            .send(self.registration.as_slice())
        {
            // A disabled node and a wrong credential are deliberately
            // indistinguishable here. Only the heartbeat can authenticate ACKs.
            Err(ureq::Error::StatusCode(401)) => return Ok(false),
            Err(e) => return Err(format!("node registration failed: {e}")),
            Ok(response) => response,
        };
        if !response.status().is_success() {
            return Err(format!("registration returned HTTP {}", response.status()));
        }
        // Old masters echo their full configuration. The success status only
        // permits a poll. Authorization still requires a decoded heartbeat.
        Ok(true)
    }

    pub(super) fn poll(
        &mut self,
        state: &NodeState,
        relay: &RwLock<RelayRegistry>,
    ) -> Result<PollResult, String> {
        // Any failed poll forces a fresh registration. A cleanup exchange
        // never renews authorization, even across a concurrent re-enable.
        let cleanup_only = !std::mem::take(&mut self.registered) && !self.register()?;
        let report = if cleanup_only {
            cleanup_report(state, relay, Vec::new())?
        } else {
            let mut report = state
                .authorization
                .lock()
                .expect("authorization gate poisoned")
                .report
                .clone();
            report.resource_version = self.config.release_version.clone();
            report
        };
        let snapshot = heartbeat(self.config, &report)?;
        if cleanup_only || snapshot.cleanup_only {
            if !cleanup_only || !snapshot.revoked_forward_ids.is_empty() {
                let ack = cleanup_report(state, relay, snapshot.revoked_forward_ids)?;
                // Further revocations remain pending for the next poll.
                // Never consume peer, relay, update or DNS grants on this path.
                heartbeat(self.config, &ack)?;
            }
            return Ok(PollResult::CleanupOnly);
        }
        let received = Instant::now();
        let desired = accept_heartbeat(state, relay, snapshot);
        self.registered = true;
        Ok(PollResult::Authorized { received, desired })
    }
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
        .header(
            pmman_protocol::control::NETWORK_VIEW_HEADER,
            pmman_protocol::control::COMPACT_NETWORK_VIEW,
        )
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
