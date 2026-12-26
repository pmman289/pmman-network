use pmman_protocol::{
    Action, ClientSnapshot, IpcRequest, IpcResponse, NodeInfo, NodeRateLimit, PortForwardEntryView,
    PortForwardProtocol, PortForwardQuota, PortForwardView, TrafficStats, UDP_PING_MAGIC,
    UDP_PING_SIZE,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
};

const CLIENT_VERSION: &str = match option_env!("PMMAN_CLIENT_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
// The display label follows the release version unless an explicit build
// override is supplied.
const CLIENT_DISPLAY_VERSION: &str = match option_env!("PMMAN_CLIENT_DISPLAY_VERSION") {
    Some(version) => version,
    None => CLIENT_VERSION,
};
mod connection_retry;
mod diagnostics;
mod invitations;
mod ipc_transport;
mod limiter;
mod node_proxy;
mod p2p;
mod process;
mod route_manager;
mod session;
mod split_routes;
#[cfg(any(windows, test))]
mod tunnel_service;
use process::*;
mod mtu;
use mtu::*;
mod firewall;
use firewall::*;
mod resolver;
use resolver::*;
mod routes;
use routes::*;
mod credentials;
use credentials::*;
mod control;
use control::*;
mod updates;
use updates::*;
mod peer_sync;
use peer_sync::*;
mod probe;
use probe::*;
mod tunnel;
mod tunnel_setup;
use tunnel::*;
mod auth;
use auth::*;
mod listener;
use listener::*;
mod commands;
use commands::*;
mod snapshot;
use snapshot::*;
mod cleanup;
mod lease;
mod lifecycle;

#[derive(Clone, Deserialize)]
struct DeviceConfig {
    #[serde(default)]
    rate_limit: NodeRateLimit,
    ipv4: String,
    ipv6: String,
    routes: Vec<String>,
    #[serde(default)]
    ipv4_mode: String,
    #[serde(default)]
    ipv6_mode: String,
    #[serde(default)]
    dns_servers: Vec<String>,
    #[serde(default)]
    dns_policy: Option<pmman_protocol::ClientDnsPolicy>,
    config_version: u64,
    device_id: String,
    server_public_key: String,
    endpoint: String,
    #[serde(default)]
    entry_id: Option<String>,
    #[serde(default)]
    physical_node_id: Option<String>,
    #[serde(default)]
    gateway_ipv4: Option<String>,
    #[serde(default)]
    gateway_ipv6: Option<String>,
    #[serde(default)]
    split_route_source: Option<String>,
}

#[derive(Clone)]
struct AuthSession {
    token: String,
    user_id: String,
    username: String,
    role: String,
    allow_ipv4_global: bool,
    allow_ipv6_global: bool,
    allow_ipv4_split: bool,
    allow_ipv6_split: bool,
}

#[derive(Deserialize, Serialize)]
struct StoredLogin {
    encrypted_login: Vec<u8>,
}

/// These fields are protected together by DPAPI. Neither the destination nor
/// the account ID can be edited separately from the encrypted password.
#[derive(Serialize, Deserialize)]
struct LoginBinding {
    control_plane: String,
    username: String,
    user_id: String,
    password: String,
}

#[derive(Clone)]
struct ServiceState {
    command_gate: Arc<Mutex<()>>,
    snapshot: Arc<Mutex<ClientSnapshot>>,
    tunnel: Arc<TunnelManager>,
    auth: Arc<Mutex<Option<AuthSession>>>,
    auth_generation: Arc<AtomicU64>,
    auth_refresh_gate: Arc<Mutex<()>>,
    selected_node: Arc<Mutex<Option<NodeInfo>>>,
}

struct ActiveConfig {
    file: tunnel_setup::TunnelFile,
    public_key: String,
    device_id: String,
    auth: session::ConnectionAuth,
    master_url: String,
}

struct Established {
    config: DeviceConfig,
    details: SplitRouteDiagnostics,
    allowed_ips: Vec<String>,
    route_count: usize,
    dns_servers: Vec<String>,
}

impl ServiceState {
    fn connection_auth(&self, session: &AuthSession) -> session::ConnectionAuth {
        session::ConnectionAuth::new(
            session.clone(),
            Arc::clone(&self.auth),
            Arc::clone(&self.auth_generation),
            Arc::clone(&self.auth_refresh_gate),
        )
    }

    fn take_auth_for_logout(&self) -> Option<AuthSession> {
        let mut auth = self.auth.lock().expect("auth state poisoned");
        self.auth_generation.fetch_add(1, Ordering::AcqRel);
        auth.take()
    }
}

struct TunnelManager {
    connect_cancelled: AtomicBool,
    session_gate: Arc<Mutex<()>>,
    p2p: Arc<Mutex<Option<Arc<p2p::Transport>>>>,
    p2p_enabled: Arc<AtomicBool>,
    tunnel_name: String,
    active_config: Arc<Mutex<Option<ActiveConfig>>>,
    heartbeat_stop: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    node_proxy: Arc<Mutex<Option<node_proxy::NodeProxy>>>,
    dns_forwarder: Arc<Mutex<Option<pmman_protocol::dns::Forwarder>>>,
    routes: Arc<route_manager::RouteManager>,
    remote_revoked: Arc<AtomicBool>,
    auth_expired: Arc<AtomicBool>,
    cleanup_pending: AtomicBool,
    revoke_notice: Arc<Mutex<Option<(String, String)>>>,
    authorization_lost: AtomicBool,
    pending_revokes: Mutex<Vec<std::thread::JoinHandle<Result<(), String>>>>,
    traffic: Arc<Mutex<TrafficStats>>,
}

enum HeartbeatResult {
    Active(NodeRateLimit),
    Revoked,
}

#[tokio::main]
async fn main() -> io::Result<()> {
    if env::args_os().any(|arg| arg == "--update-probe") {
        // A short-lived, status-only process. It never creates a tunnel manager,
        // unprotects credentials, starts a login or touches routes/firewall rules.
        return tokio::time::timeout(
            std::time::Duration::from_secs(35),
            run_listener(|| Ok(()), lifecycle::probe_response),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "update probe expired"))?;
    }
    diagnostics::log("lifecycle", "service_start");
    let tunnel = Arc::new(TunnelManager::from_environment());
    let p2p_enabled = load_p2p_preference();
    tunnel.p2p_enabled.store(p2p_enabled, Ordering::Release);
    let state = ServiceState {
        command_gate: Arc::new(Mutex::new(())),
        auth_refresh_gate: Arc::new(Mutex::new(())),
        snapshot: Arc::new(Mutex::new(ClientSnapshot {
            p2p_enabled,
            auth_restore_pending: true,
            state: "disconnected".into(),
            message: "正在检查本机连接状态".into(),
            node_selection: "auto".into(),
            ipv4_mode: "internal".into(),
            ipv6_mode: "internal".into(),
            ..Default::default()
        })),
        tunnel,
        auth: Arc::new(Mutex::new(None)),
        auth_generation: Arc::new(AtomicU64::new(0)),
        selected_node: Arc::new(Mutex::new(None)),
    };
    let boot = state.clone();
    run_listener(
        move || lifecycle::start(boot),
        move |request| handle_request(&state, request),
    )
    .await
}

#[cfg(test)]
mod tests;
