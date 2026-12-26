//! Directory authorization and incremental reconciliation of WireGuard peers.
//! Never hold the tunnel mutation gate while fetching or validating a snapshot.
use super::*;
use pmman_protocol::p2p::{valid_candidate, Advertisement, Directory, Peer};
use route_manager::RouteSpec;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::{IpAddr, UdpSocket},
    time::{Duration, Instant},
};
use uuid::Uuid;

const DIRECTORY_LEASE: Duration = Duration::from_secs(30);
const MUTATION_BUDGET: Duration = Duration::from_secs(3);

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(super) fn start_peer_sync(
    transport: Arc<p2p::Transport>,
    tunnel: String,
    master: String,
    mut auth: session::ConnectionAuth,
    assigned: &DeviceConfig,
    public_key: String,
    stop: Arc<AtomicBool>,
    session_gate: Arc<Mutex<()>>,
    routes: Arc<route_manager::RouteManager>,
) {
    let assigned = assigned.clone();
    std::thread::spawn(move || {
        let url = format!("{master}/v1/devices/{}/p2p", assigned.device_id);
        let mut peers = Installed::default();
        let mut underlay_checked = Instant::now();
        let mut snapshot: Option<Snapshot> = None;
        let backend = WindowsPeers {
            tunnel,
            routes,
            transport: &transport,
            stop: &stop,
            gate: &session_gate,
        };
        while !stop.load(Ordering::Acquire) {
            let mut warning = None;
            if underlay_checked.elapsed() >= Duration::from_secs(10) {
                if let Err(error) = transport.refresh_underlay() {
                    warning = Some(format!("网络接口刷新失败，正在重试：{error}"));
                }
                underlay_checked = Instant::now();
            }
            if stop.load(Ordering::Acquire) {
                break;
            }
            let enabled = transport.enabled.load(Ordering::Acquire);
            let input = Advertisement {
                public_key: public_key.clone(),
                enabled,
                candidates: if enabled {
                    transport.candidates()
                } else {
                    Vec::new()
                },
            };
            let mut denied = false;
            let result = auth
                .call(|session| {
                    if stop.load(Ordering::Acquire) {
                        return Err("连接已结束".into());
                    }
                    let response = control_agent()
                        .post(&url)
                        .header("Authorization", &format!("Bearer {}", session.token))
                        .send_json(&input)
                        .map_err(|e| e.to_string())?;
                    let status = response.status().as_u16();
                    denied = matches!(status, 401 | 403 | 404);
                    let body = response
                        .into_body()
                        .read_to_string()
                        .map_err(|e| e.to_string())?;
                    parse_peer_directory_response(status, &body)
                })
                .and_then(|directory| Snapshot::new(directory, &assigned, &public_key));
            if stop.load(Ordering::Acquire) {
                break;
            }
            match result {
                Ok(next) => snapshot = Some(next),
                Err(error) => {
                    if denied
                        || session::is_permanent_auth_error(&error)
                        || snapshot
                            .as_ref()
                            .is_some_and(|s| s.valid_until <= Instant::now())
                    {
                        snapshot = None;
                    }
                    warning = Some(format!("设备互联暂不可用：{error}"));
                }
            }
            // Refreshes never renew the deadline on a cached response.
            let state = peers.reconcile(
                snapshot.as_ref(),
                &backend,
                &stop,
                Instant::now() + MUTATION_BUDGET,
            );
            if stop.load(Ordering::Acquire) {
                break;
            }
            *transport.message.lock().unwrap() = match state {
                Err(error) => format!("互联配置待重试：{error}"),
                Ok(()) => warning.unwrap_or_else(|| {
                    if transport.enabled.load(Ordering::Acquire) {
                        "设备互联已就绪，优先直连"
                    } else {
                        "直连已关闭，使用节点中转"
                    }
                    .into()
                }),
            };
            for _ in 0..10 {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
}

/// Decode the P2P directory response without turning an empty error response
/// into the misleading `json: EOF` message.  Axum intentionally returns an
/// empty body for some status-only failures (notably 503), while proxies may
/// return an HTML or empty 502.  The client needs to preserve the distinction
/// because a directory failure is recoverable and does not invalidate an
/// already installed peer set.
pub(super) fn parse_peer_directory_response(
    status: u16,
    body: &str,
) -> Result<pmman_protocol::p2p::Directory, String> {
    if !(200..300).contains(&status) {
        let detail = serde_json::from_str::<ControlPlaneError>(body)
            .ok()
            .map(|error| error.error)
            .filter(|error| !error.trim().is_empty())
            .unwrap_or_else(|| match status {
                401 => "登录会话已失效".into(),
                403 => "当前账户无权使用客户端互联".into(),
                404 => "设备不存在或已被撤销".into(),
                502 => "主控暂时无法访问节点".into(),
                503 => "当前没有健康节点".into(),
                _ => "主控未返回详细错误".into(),
            });
        return Err(format!("主控 HTTP {status}；{detail}"));
    }
    serde_json::from_str(body).map_err(|error| format!("主控返回的互联目录无效：{error}"))
}

/// These fields change the OS binding or the pair authorization. A toggle,
/// username or NAT candidate refresh must leave an established bridge intact.
#[derive(Clone, Eq, PartialEq)]
struct Binding {
    id: Uuid,
    key: String,
    secret: String,
    routes: [RouteSpec; 2],
}

fn host_route(value: &str, prefix_len: u8) -> Result<RouteSpec, String> {
    let (ip, prefix) = value
        .split_once('/')
        .map_or((value, None), |(ip, prefix)| (ip, Some(prefix)));
    let destination = ip.parse::<IpAddr>().map_err(|_| "互联地址无效")?;
    if (prefix_len == 32) != destination.is_ipv4()
        || prefix.is_some_and(|p| p.parse::<u8>().ok() != Some(prefix_len))
        || !valid_candidate((destination, 1).into())
        || matches!(destination, IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some())
    {
        return Err("互联设备须使用有效的单播主机地址".into());
    }
    Ok(RouteSpec {
        destination,
        prefix_len,
        metric: 5,
    })
}

impl Binding {
    fn parse(peer: &Peer) -> Result<Self, String> {
        use base64::Engine;
        if peer.device_id.is_nil()
            || peer.public_key.len() != 44
            || !base64::engine::general_purpose::STANDARD
                .decode(&peer.public_key)
                .is_ok_and(|bytes| bytes.len() == 32 && bytes.iter().any(|b| *b != 0))
            || peer.secret.len() != 64
            || !peer.secret.bytes().all(|b| b.is_ascii_hexdigit())
            || peer.candidates.len() > 16
            || peer.candidates.iter().any(|candidate| {
                !valid_candidate(*candidate)
                    || matches!(candidate.ip(), IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some())
            })
        {
            return Err("互联设备的身份或候选地址无效".into());
        }
        Ok(Self {
            id: peer.device_id,
            key: peer.public_key.clone(),
            secret: peer.secret.clone(),
            routes: [host_route(&peer.ipv4, 32)?, host_route(&peer.ipv6, 128)?],
        })
    }
}

struct Snapshot {
    directory: Directory,
    bindings: HashMap<Uuid, Binding>,
    valid_until: Instant,
}

impl Snapshot {
    fn new(
        directory: Directory,
        assigned: &DeviceConfig,
        public_key: &str,
    ) -> Result<Self, String> {
        if Uuid::parse_str(&assigned.device_id).ok() != Some(directory.device_id)
            || directory.relay_token.is_empty()
            || !valid_candidate(directory.relay_endpoint)
        {
            return Err("互联目录与当前设备不匹配或中转节点无效".into());
        }
        directory.relay_rate_limit.validate()?;
        let mut keys = HashSet::from([public_key, assigned.server_public_key.as_str()]);
        let mut addresses = HashSet::new();
        for host in [
            Some(assigned.ipv4.as_str()),
            Some(assigned.ipv6.as_str()),
            assigned.gateway_ipv4.as_deref(),
            assigned.gateway_ipv6.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            let ip = host
                .split('/')
                .next()
                .unwrap_or("")
                .parse::<IpAddr>()
                .map_err(|_| "本机或网关地址无效")?;
            addresses.insert(ip);
        }
        let mut bindings = HashMap::with_capacity(directory.peers.len());
        for peer in &directory.peers {
            let binding = Binding::parse(peer)?;
            if binding.id == directory.device_id
                || !keys.insert(&peer.public_key)
                || binding
                    .routes
                    .iter()
                    .any(|r| !addresses.insert(r.destination))
                || bindings.insert(binding.id, binding).is_some()
            {
                return Err("互联目录中的设备、公钥或地址发生冲突".into());
            }
        }
        Ok(Self {
            directory,
            bindings,
            valid_until: Instant::now() + DIRECTORY_LEASE,
        })
    }
}

/// Keep the port bound until the matching kernel peer is gone. In particular,
/// a failed transport update must not expose the old loopback endpoint to a
/// different local process that happens to acquire the ephemeral port.
struct Active {
    binding: Binding,
    bridge: Arc<UdpSocket>,
}

struct Retiring {
    active: Active,
    transport: bool,
    wireguard: bool,
    routes: bool,
}

impl Retiring {
    fn new(active: Active, published: bool) -> Self {
        Self {
            active,
            transport: published,
            wireguard: true,
            routes: true,
        }
    }

    fn cleanup(&mut self, backend: &impl Backend) -> Result<(), String> {
        let mut failures = Vec::new();
        if self.wireguard {
            match backend.remove_peer(&self.active.binding) {
                Ok(()) => self.wireguard = false,
                Err(error) => failures.push(error),
            }
        }
        if self.routes {
            match backend.remove_routes(&self.active.binding) {
                Ok(()) => self.routes = false,
                Err(error) => failures.push(error),
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("；"))
        }
    }
}

#[derive(Default)]
struct Installed {
    active: HashMap<Uuid, Active>,
    retiring: VecDeque<Retiring>,
    cursor: Option<Uuid>,
}

impl Installed {
    fn drain_retired(
        &mut self,
        backend: &impl Backend,
        deadline: Instant,
        stop: &AtomicBool,
        first_error: &mut Option<String>,
    ) {
        for _ in 0..self.retiring.len() {
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                break;
            }
            let mut item = self.retiring.pop_front().expect("pending cleanup");
            if let Err(error) = item.cleanup(backend) {
                first_error.get_or_insert(error);
            }
            if item.transport || item.routes || item.wireguard {
                self.retiring.push_back(item);
            }
        }
    }

    fn reconcile(
        &mut self,
        snapshot: Option<&Snapshot>,
        backend: &impl Backend,
        stop: &AtomicBool,
        deadline: Instant,
    ) -> Result<(), String> {
        let snapshot = snapshot.filter(|s| s.valid_until > Instant::now());
        let deadline = snapshot.map_or(deadline, |s| deadline.min(s.valid_until));
        // Stop forwarding revoked peers before any potentially slow WG
        // command. A failed deletion remains excluded from subsequent updates.
        for (id, active) in self.active.extract_if(|id, active| {
            snapshot.and_then(|s| s.bindings.get(id)) != Some(&active.binding)
        }) {
            debug_assert_eq!(id, active.binding.id);
            self.retiring.push_back(Retiring::new(active, true));
        }
        let publication = backend.publish(snapshot, &self.active);
        if publication.is_ok() {
            for item in &mut self.retiring {
                item.transport = false;
            }
        }
        let mut error = None;
        self.drain_retired(backend, deadline, stop, &mut error);
        publication?;
        let Some(target) = snapshot else {
            return if self.retiring.is_empty() {
                Ok(())
            } else {
                Err(error.unwrap_or_else(|| format!("正在清理 {} 个旧设备", self.retiring.len())))
            };
        };

        // Keep failed removals isolated to the affected device, key and
        // addresses. A healthy independent peer can still be installed.
        let mut blocked_ids = HashSet::new();
        let mut blocked_keys = HashSet::new();
        let mut blocked_addresses = HashSet::new();
        for item in &self.retiring {
            let binding = &item.active.binding;
            blocked_ids.insert(binding.id);
            blocked_keys.insert(&binding.key);
            blocked_addresses.extend(binding.routes.iter().map(|route| route.destination));
        }
        // Rotate the starting point so one slow peer cannot starve the rest
        // across bounded batches. The master does not guarantee peer order.
        let mut missing: Vec<_> = target
            .bindings
            .values()
            .filter(|peer| {
                !self.active.contains_key(&peer.id)
                    && !blocked_ids.contains(&peer.id)
                    && !blocked_keys.contains(&peer.key)
                    && !peer
                        .routes
                        .iter()
                        .any(|route| blocked_addresses.contains(&route.destination))
            })
            .map(|peer| peer.id)
            .collect();
        missing.sort_unstable();
        if let Some(last) = self.cursor {
            let offset = missing.partition_point(|id| *id <= last);
            missing.rotate_left(offset);
        }
        let mut staged = Vec::new();
        let mut deferred = std::mem::take(&mut self.retiring);
        for id in missing {
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                break;
            }
            self.cursor = Some(id);
            let binding = &target.bindings[&id];
            let (bridge, port) = match open_bridge() {
                Ok(pair) => pair,
                Err(e) => {
                    error.get_or_insert_with(|| format!("创建本地互联端点失败：{e}"));
                    break;
                }
            };
            let active = Active {
                binding: binding.clone(),
                bridge,
            };
            // A timed out WG process might have already modified the kernel.
            // Cleanup is idempotent, including attempts with no created rows.
            if let Err(e) = backend
                .install_peer(binding, port)
                .and_then(|_| backend.install_routes(binding))
            {
                error.get_or_insert(e);
                self.retiring.push_back(Retiring::new(active, false));
                continue;
            }
            self.active.insert(id, active);
            staged.push(id);
        }
        if !staged.is_empty() {
            if let Err(e) = backend.publish(Some(target), &self.active) {
                error.get_or_insert(e);
                for id in staged {
                    let active = self.active.remove(&id).expect("staged peer");
                    self.retiring.push_back(Retiring::new(active, false));
                }
            }
        }
        self.drain_retired(backend, deadline, stop, &mut error);
        deferred.append(&mut self.retiring);
        self.retiring = deferred;
        if let Some(error) = error {
            return Err(error);
        }
        if !self.retiring.is_empty() {
            return Err(format!("正在清理 {} 个旧设备", self.retiring.len()));
        }
        if self.active.len() != target.bindings.len() {
            return Err(format!(
                "正在同步互联设备（{}/{}）",
                self.active.len(),
                target.bindings.len()
            ));
        }
        Ok(())
    }
}

fn open_bridge() -> io::Result<(Arc<UdpSocket>, u16)> {
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    socket.set_nonblocking(true)?;
    let port = socket.local_addr()?.port();
    Ok((Arc::new(socket), port))
}

trait Backend {
    fn publish(
        &self,
        snapshot: Option<&Snapshot>,
        active: &HashMap<Uuid, Active>,
    ) -> Result<(), String>;
    fn install_peer(&self, binding: &Binding, port: u16) -> Result<(), String>;
    fn remove_peer(&self, binding: &Binding) -> Result<(), String>;
    fn install_routes(&self, binding: &Binding) -> Result<(), String>;
    fn remove_routes(&self, binding: &Binding) -> Result<(), String>;
}

#[cfg(windows)]
struct WindowsPeers<'a> {
    tunnel: String,
    routes: Arc<route_manager::RouteManager>,
    transport: &'a p2p::Transport,
    stop: &'a AtomicBool,
    gate: &'a Mutex<()>,
}

#[cfg(windows)]
impl WindowsPeers<'_> {
    /// Each mutation rechecks cancellation after acquiring the fixed-name
    /// tunnel gate. A late HTTP response can never change a newer session.
    fn guarded(&self, operation: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let _session = live_session(self.gate, self.stop).ok_or("连接已结束")?;
        operation()
    }

    fn configure(&self, binding: &Binding, args: &[&str]) -> Result<(), String> {
        self.guarded(|| {
            let output = command_output_timeout(
                hidden_command(TunnelManager::wireguard_cli())
                    .args(["set", &self.tunnel, "peer", &binding.key])
                    .args(args),
                Duration::from_secs(3),
            )
            .map_err(|e| format!("WireGuard 互联配置未完成：{e}"))?;
            if output.status.success() {
                Ok(())
            } else {
                Err(format!("WireGuard 互联配置失败（{}）", output.status))
            }
        })
    }
}

#[cfg(windows)]
impl Backend for WindowsPeers<'_> {
    fn publish(
        &self,
        snapshot: Option<&Snapshot>,
        active: &HashMap<Uuid, Active>,
    ) -> Result<(), String> {
        let lease = snapshot.map(|s| (s.directory.clone(), s.valid_until));
        let bridges = active
            .iter()
            .map(|(&id, peer)| (id, Arc::clone(&peer.bridge)))
            .collect();
        self.transport.update(lease, bridges)
    }

    fn install_peer(&self, binding: &Binding, port: u16) -> Result<(), String> {
        let [v4, v6] = &binding.routes;
        self.configure(
            binding,
            &[
                "endpoint",
                &format!("127.0.0.1:{port}"),
                "allowed-ips",
                &format!("{},{}", v4.cidr(), v6.cidr()),
                "persistent-keepalive",
                "0",
            ],
        )
    }

    fn remove_peer(&self, binding: &Binding) -> Result<(), String> {
        self.configure(binding, &["remove"])
    }

    fn install_routes(&self, binding: &Binding) -> Result<(), String> {
        self.guarded(|| self.routes.install_peer(binding.id, &binding.routes))
    }

    fn remove_routes(&self, binding: &Binding) -> Result<(), String> {
        self.guarded(|| self.routes.remove_peer(binding.id, &binding.routes))
    }
}

#[cfg(test)]
mod tests;
