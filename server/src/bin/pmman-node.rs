use pmman_protocol::p2p::{RelayPeer, RelayRegistry, MAX_DATAGRAM};
use pmman_protocol::{
    AppliedPortForward, NodeNetworkConfig, NodePortForward, PortForwardSyncError, UDP_PING_MAGIC,
    UDP_PING_SIZE,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};
use uuid::Uuid;

const MASTER_AUTH_LEASE: Duration = Duration::from_secs(30);
const KERNEL_COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const PMMAN_RETURN_RULE_PRIORITY: &str = "10000";

#[path = "../node_forward_routing.rs"]
mod node_forward_routing;

#[path = "../node/config.rs"]
mod config;
use config::*;
#[path = "../node/gateway.rs"]
mod gateway;
use gateway::*;
#[path = "../gateway_transition.rs"]
mod gateway_transition;
use gateway_transition::{GatewayTransition, GATEWAY_PROTOCOL};
#[path = "../node/forward.rs"]
mod forward;
use forward::*;
#[path = "../node/dns.rs"]
mod dns;
use dns::*;
#[path = "../node/control.rs"]
mod control;
use control::*;
#[path = "../node/release.rs"]
mod release;
use release::*;
#[path = "../node/command.rs"]
mod command;
use command::*;
#[path = "../node/probe.rs"]
mod probe;
use probe::*;
#[path = "../node/inventory.rs"]
mod inventory;
#[path = "../node/reconcile.rs"]
mod reconcile;
use reconcile::*;

#[derive(Default)]
struct AuthorizationState {
    quarantined: bool,
    last_heartbeat: Option<Instant>,
    report: NodeHeartbeatRequest,
    // Retain orphan routes even after their kernel peer has been removed.
    pending_cleanup: HashMap<String, PeerState>,
}

impl AuthorizationState {
    fn expired(&self, now: Instant) -> bool {
        self.last_heartbeat
            .is_none_or(|seen| now.saturating_duration_since(seen) >= MASTER_AUTH_LEASE)
    }
}

#[derive(Clone)]
struct NodeConfig {
    node_id: String,
    name: String,
    probe_endpoint: String,
    wireguard_endpoint: String,
    region: Option<String>,
    master_url: String,
    node_token: String,
    probe_listen: SocketAddr,
    interface: String,
    private_key_path: String,
    ipv4_address: Option<String>,
    ipv6_address: Option<String>,
    // A pre-upgrade process may have installed these even when registration
    // failed. They may be retired on the first confirmed gateway snapshot,
    // but must never be reinstalled from a stale environment.
    bootstrap_addresses: Vec<std::net::IpAddr>,
    listen_port: u16,
    server_public_key: String,
    wg_binary: String,
    nft_binary: String,
    forward_table: String,
    // Used only on a reconciliation-local clone, never persisted or advertised.
    command_deadline: Option<Instant>,
    route_table: Option<String>,
    ip_binary: String,
    ipv4_split_routes_file: Option<String>,
    ipv6_split_routes_file: Option<String>,
    dns_ipv4: Option<String>,
    dns_ipv6: Option<String>,
    pmmandns_upstreams: Vec<String>,
    pmmandns_domestic_upstreams: Vec<String>,
    pmmandns_foreign_upstreams: Vec<String>,
    pmmandns_domestic_rules_file: Option<String>,
    pmmandns_foreign_rules_file: Option<String>,
    pmmandns_default_group: String,
    release_version: Option<String>,
    binary_path: String,
    version_path: String,
    geosite_cache_path: PathBuf,
    service_name: String,
}

#[derive(Clone)]
struct NodeState {
    config: Arc<RwLock<NodeConfig>>,
    peers: Arc<RwLock<HashMap<Uuid, PeerState>>>,
    pmmandns: Arc<PmmanDnsRuntime>,
    // Serialize renewal, reconciliation and expiry, including all kernel writes.
    authorization: Arc<Mutex<AuthorizationState>>,
}

#[derive(Clone, PartialEq, Eq)]
struct PeerState {
    public_key: String,
    ipv4: String,
    ipv6: String,
    config_version: u64,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Serialize)]
struct NodeRegistration<'a> {
    gateway_protocol: u8,
    node_id: &'a str,
    name: &'a str,
    probe_endpoint: &'a str,
    network: NodeNetworkConfig,
    wireguard_endpoint: &'a str,
    region: &'a Option<String>,
    server_public_key: &'a str,
    route_table: &'a Option<String>,
    wireguard_interface: &'a str,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodeRelease {
    version: String,
    #[serde(rename = "fileName")]
    _file_name: String,
    sha256: String,
    size: u64,
    #[serde(rename = "publishedAt")]
    _published_at: String,
}

#[derive(Deserialize, Serialize)]
struct UpdateRetryState {
    version: String,
    attempts: u32,
    next_retry_unix: i64,
}

#[derive(Deserialize)]
struct NodeHeartbeatResponse {
    #[serde(default)]
    gateway_transition: Option<GatewayTransition>,
    #[serde(default)]
    cleanup_only: bool,
    #[serde(default)]
    relay_peers: Vec<RelayPeer>,
    active: Vec<ActiveNodePeer>,
    route_table: Option<String>,
    #[serde(default)]
    network: NodeNetworkConfig,
    #[serde(default)]
    release: Option<NodeRelease>,
    #[serde(default)]
    geosite: Option<pmman_protocol::GeositeConfig>,
    #[serde(default)]
    port_forwards: Vec<NodePortForward>,
    #[serde(default)]
    revoked_forward_ids: Vec<String>,
    #[serde(default)]
    port_forward_snat_ipv4: Option<String>,
}
#[derive(Deserialize)]
struct ActiveNodePeer {
    device_id: Uuid,
    public_key: String,
    ipv4: String,
    ipv6: String,
    config_version: u64,
}
#[derive(Clone, Serialize, Default)]
struct NodeHeartbeatRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    applied_gateway_transition: Option<Uuid>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cleanup_only: bool,
    applied: Vec<AppliedPeer>,
    errors: Vec<SyncError>,
    route_table: Option<String>,
    cleanup_ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource_version: Option<String>,
    #[serde(default)]
    applied_port_forwards: Vec<AppliedPortForward>,
    #[serde(default)]
    port_forward_errors: Vec<PortForwardSyncError>,
    #[serde(default)]
    released_forward_ids: Vec<String>,
}
#[derive(Clone, Serialize)]
struct AppliedPeer {
    device_id: Uuid,
    public_key: String,
    config_version: u64,
}
#[derive(Clone, Serialize)]
struct SyncError {
    device_id: Uuid,
    public_key: String,
    config_version: u64,
    error: String,
}

fn initialize_network(
    config: &NodeConfig,
    relay: Arc<RwLock<RelayRegistry>>,
) -> Result<Probe, String> {
    // Reserve the local probe port before touching any existing gateway.
    // The public probe endpoint may be translated to a different local port.
    if config.probe_listen.port() == 0
        || config.probe_listen.port() == config.listen_port
        || endpoint_port(&config.probe_endpoint)? == config.listen_port
    {
        return Err("UDP probe requires a dedicated, nonzero port".into());
    }
    let probe = start_udp_probe(config.probe_listen, relay)?;
    ensure_wireguard_interface(config)?;
    Ok(probe)
}

/// A registration may describe an old bootstrap long after an operator moved
/// a gateway. Never install it at startup or during offline quarantine.
fn initial_runtime_config(bootstrap: &NodeConfig) -> NodeConfig {
    NodeConfig {
        bootstrap_addresses: [&bootstrap.ipv4_address, &bootstrap.ipv6_address]
            .into_iter()
            .flatten()
            .filter_map(|address| host_address(address))
            .collect(),
        ipv4_address: None,
        ipv6_address: None,
        ..bootstrap.clone()
    }
}

fn main() -> Result<(), String> {
    let config = config_from_environment();
    let mut master = MasterSync::new(&config)?;
    let shutdown = shutdown_receiver()?;
    let relay = Arc::new(RwLock::new(RelayRegistry::default()));
    let runtime_config = initial_runtime_config(&config);
    let _probe = initialize_network(&runtime_config, Arc::clone(&relay))?;
    let state = NodeState {
        pmmandns: Arc::new(PmmanDnsRuntime::default()),
        config: Arc::new(RwLock::new(runtime_config)),
        peers: Arc::new(RwLock::new(HashMap::new())),
        authorization: Arc::new(Mutex::new(AuthorizationState::default())),
    };
    // Expiry has its own worker even while the master is not responding.
    let expiry_state = state.clone();
    let expiry_relay = Arc::clone(&relay);
    let (stop, stopping) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || loop {
        expire_authorization(&expiry_state, &expiry_relay, Instant::now());
        if !matches!(
            stopping.recv_timeout(Duration::from_millis(250)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    });
    println!(
        "{}",
        serde_json::json!({"event":"node_started","node_id":config.node_id})
    );
    let mut failures = 0u32;
    let mut updater = UpdateManager::default();
    loop {
        let registered = master.registered();
        let delay = match master.poll(&state, &relay) {
            Ok(PollResult::Authorized { received, desired }) => {
                if !registered || failures != 0 {
                    println!(
                        "{}",
                        serde_json::json!({"event":"node_synchronized","node_id":config.node_id,"previous_failures":failures})
                    );
                }
                failures = 0;
                if received.elapsed() < MASTER_AUTH_LEASE {
                    updater.observe(&config, desired);
                }
                Duration::from_secs(1)
            }
            Ok(PollResult::CleanupOnly) => {
                if registered || failures != 0 {
                    println!(
                        "{}",
                        serde_json::json!({"event":"node_cleanup_confirmed","node_id":config.node_id})
                    );
                }
                failures = 0;
                Duration::from_secs(8)
            }
            Err(error) => {
                failures = failures.saturating_add(1);
                if failures.is_power_of_two() || failures.is_multiple_of(30) {
                    eprintln!(
                        "{}",
                        serde_json::json!({"event":"master_sync_failed","attempt":failures,"error":error})
                    );
                }
                Duration::from_secs(1u64 << failures.min(3))
            }
        };
        if !matches!(
            shutdown.recv_timeout(delay),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    drop(stop);
    watchdog
        .join()
        .map_err(|_| "node authorization watchdog failed")?;
    // Force revocation while this process still owns its private interface.
    // Avoid sleep-only grace periods. Failed removals retain a retry ledger.
    state
        .authorization
        .lock()
        .expect("authorization gate poisoned")
        .last_heartbeat = None;
    for _ in 0..2 {
        expire_authorization(&state, &relay, Instant::now());
        if state
            .authorization
            .lock()
            .expect("authorization gate poisoned")
            .report
            .cleanup_ok
        {
            println!(
                "{}",
                serde_json::json!({"event":"node_stopped","cleanup_ok":true})
            );
            return Ok(());
        }
    }
    Err("node stopped with outstanding kernel cleanup".into())
}

fn shutdown_receiver() -> Result<std::sync::mpsc::Receiver<()>, String> {
    use tokio::signal::unix::{signal, SignalKind};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .map_err(|e| e.to_string())?;
    let (mut term, mut interrupt) = {
        let _entered = runtime.enter();
        (
            signal(SignalKind::terminate()).map_err(|e| e.to_string())?,
            signal(SignalKind::interrupt()).map_err(|e| e.to_string())?,
        )
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        runtime.block_on(async move {
            tokio::select! {_=term.recv()=>(),_=interrupt.recv()=>()}
        });
        let _ = sender.send(());
    });
    Ok(receiver)
}

#[cfg(test)]
#[path = "../node/tests.rs"]
mod tests;
