use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signer, SigningKey};
use pmman_protocol::release::Manifest as ClientReleaseManifest;
use pmman_protocol::{NodeNetworkConfig, NodeRateLimit};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex, OnceLock, RwLock},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
mod address_pools;
mod db;
mod diagnostic_admin;
mod http;
mod installer;
mod invitations;
mod lifecycle;
#[cfg(test)]
mod node_lock_tests;
mod p2p;
mod port_forward;
mod runtime;
mod user_deletion;

mod addressing;
use addressing::*;
mod account_record;
use account_record::*;
mod accounts;
use accounts::*;
mod gateway;
use gateway::*;
mod connections;
use connections::*;
mod nodes;
use nodes::*;
mod forward_api;
use forward_api::*;
mod releases;
use releases::*;
mod resources;
use resources::*;
mod routes;
use routes::*;
mod bootstrap;
use bootstrap::*;

#[cfg(test)]
mod master_tests;
#[cfg(test)]
mod test_database;
#[cfg(test)]
mod tests;

static ADMIN_ASSETS: include_dir::Dir<'_> =
    include_dir::include_dir!("$CARGO_MANIFEST_DIR/admin-dist");

const DEFAULT_IPV4_POOL: &str = "10.88.0.0/24";
const DEFAULT_IPV6_POOL: &str = "fd88:1000::/64";
const DEFAULT_INTERNAL_CIDRS: &[&str] = &["10.20.0.0/16", "fd20:1000::/48"];
// The client renews every ten seconds. A crashed client must not leave an
// authorized gateway key forever; preserve its address lease for reconnect.
const CLIENT_AUTH_LEASE_SECONDS: i64 = 60;
static CLIENT_RELEASE_MUTATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static DIAGNOSTIC_UPLOADS: OnceLock<Mutex<HashMap<String, DateTime<Utc>>>> = OnceLock::new();

const MAX_CLIENT_DIAGNOSTIC_BYTES: usize = 768 * 1024;
const DIAGNOSTIC_UPLOAD_INTERVAL_SECONDS: i64 = 60;
const MAX_DIAGNOSTIC_REPORTS_PER_USER: usize = 5;

fn client_release_mutation_lock() -> &'static Mutex<()> {
    CLIENT_RELEASE_MUTATION_LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Clone)]
struct AppState {
    database: Option<Arc<db::PgStore>>,
    p2p: Arc<RwLock<HashMap<Uuid, p2p::Registration>>>,
    devices: Arc<RwLock<HashMap<Uuid, Device>>>,
    users: Arc<RwLock<HashMap<String, UserAccount>>>,
    user_store: Option<PathBuf>,
    sessions: Arc<RwLock<HashMap<String, Session>>>,
    pool: Arc<RwLock<AddressPool>>,
    address_pools: Arc<RwLock<Option<address_pools::Registry>>>,
    internal_cidrs: Arc<RwLock<Vec<String>>>,
    settings_store: Option<PathBuf>,
    nodes: Arc<RwLock<HashMap<String, Node>>>,
    node_access_entries: Arc<RwLock<HashMap<String, NodeAccessEntry>>>,
    node_store: Option<PathBuf>,
    node_resource_dir: Option<PathBuf>,
    port_forward_store: port_forward::PortForwardStore,
    orphan_targets: Arc<RwLock<lifecycle::OrphanTargets>>,
    geosite_dir: Option<PathBuf>,
    client_release_dir: Option<PathBuf>,
    client_release_private_key: Option<Arc<SigningKey>>,
    diagnostic_dir: Option<PathBuf>,
    gateway: GatewayConfig,
}

#[derive(Debug, Serialize)]
struct ErrorResponse {
    error: String,
}

fn server_error(error: String) -> (StatusCode, Json<ErrorResponse>) {
    (StatusCode::BAD_GATEWAY, Json(ErrorResponse { error }))
}

fn main() {
    validate_production_storage_configuration();
    // Refuse a misconfigured signer before connecting to (and migrating) PostgreSQL.
    let release_key = release_signing_key().expect("invalid client release signing configuration");
    // Refuse a duplicate local process before touching durable state.
    let addr: SocketAddr = env::var("PMMAN_MASTER_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .expect("invalid PMMAN_MASTER_LISTEN");
    let listener = std::net::TcpListener::bind(addr).expect("cannot bind PMMAN_MASTER_LISTEN");
    listener
        .set_nonblocking(true)
        .expect("cannot initialize master listener");
    let database_url = env::var("PMMAN_DATABASE_URL").expect("PMMAN_DATABASE_URL must be set");
    // The `postgres` crate is synchronous and starts its own runtime. Finish
    // all database-backed bootstrap work before creating Tokio for HTTP.
    let database =
        Arc::new(db::PgStore::connect(&database_url).expect("无法初始化 PostgreSQL 持久化存储"));
    let bootstrap = if database
        .get_document("users")
        .expect("读取初始化账户失败")
        .is_none()
    {
        seed_users()
    } else {
        HashMap::new()
    };
    let state = new_state_with_database(
        GatewayConfig::from_environment(),
        bootstrap,
        Some(database),
        release_key,
    );
    load_network_settings(&state).expect("invalid network settings storage");
    load_user_registry(&state).expect("invalid user storage");
    load_node_registry(&state).expect("invalid node enrollment storage");
    load_node_access_entries(&state).expect("invalid node access entry storage/bootstrap");
    load_device_registry(&state).expect("invalid device storage");
    address_pools::initialize(&state).expect("invalid address pool storage/migration");
    load_node_bootstrap(&state).expect("invalid node enrollment bootstrap");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("无法创建 Tokio runtime");
    let result = runtime.block_on(runtime::serve(listener, state));
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    result.expect("控制面服务异常退出");
}
