//! WireGuard remains the encryption engine. Loopback peer endpoints let this
//! transport detect demand without intercepting user IP packets or moving routes.
#[cfg(windows)]
#[path = "upnp.rs"]
mod upnp;

use crate::limiter::{datagram_cost, Direction, RateLimiter};
use pmman_protocol::p2p::*;
use pmman_protocol::NodeRateLimit;
use std::{
    collections::{HashMap, VecDeque},
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

#[cfg(windows)]
use std::net::IpAddr;

/// Keep the three sources separate. Neither a delayed gateway renewal nor a
/// reflected public address can become the local address of an IGD mapping.
#[derive(Default)]
struct Candidates {
    local: Vec<SocketAddr>,
    reflected: Option<SocketAddr>,
    mapped: Option<(SocketAddr, Instant)>,
}

impl Candidates {
    fn local_v4(&self) -> Option<std::net::SocketAddrV4> {
        self.local.iter().find_map(|address| match address {
            SocketAddr::V4(v4) => Some(*v4),
            SocketAddr::V6(_) => None,
        })
    }

    fn refresh(&mut self, local: Vec<SocketAddr>) {
        let previous = self.local_v4();
        self.local = local;
        self.reflected = None;
        if self.local_v4() != previous {
            self.mapped = None;
        }
    }

    fn advertised(&self) -> Vec<SocketAddr> {
        let mut result = Vec::with_capacity(16);
        let mapped = self
            .mapped
            .filter(|(_, until)| *until > Instant::now())
            .map(|(addr, _)| addr);
        for address in self
            .reflected
            .into_iter()
            .chain(mapped)
            .chain(self.local.iter().copied())
        {
            if !result.contains(&address) {
                result.push(address);
                if result.len() == 16 {
                    break;
                }
            }
        }
        result
    }
}

pub struct Transport {
    pub enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    pub statuses: Arc<Mutex<Vec<PeerStatus>>>,
    pub traffic: Arc<Mutex<pmman_protocol::TrafficStats>>,
    pub message: Arc<Mutex<String>>,
    pub upnp_status: Arc<Mutex<String>>,
    sender: mpsc::SyncSender<Update>,
    candidates: Arc<Mutex<Candidates>>,
    underlay_v4: UdpSocket,
    underlay_v6: Option<UdpSocket>,
    #[cfg(windows)]
    upnp_worker: Option<std::thread::JoinHandle<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
struct Update {
    lease: Option<(Directory, Instant)>,
    bridges: HashMap<Uuid, Arc<UdpSocket>>,
}
struct Pending {
    sequence: u64,
    packet: Vec<u8>,
    sent: Instant,
    direct: Option<SocketAddr>,
    relayed: bool,
    attempts: u8,
}
struct Link {
    peer: Peer,
    bridge: Arc<UdpSocket>,
    activity: Option<Instant>,
    direct: Option<(SocketAddr, Instant)>,
    // A probe only proves that a small authenticated UDP packet can travel.
    // Keep that candidate separate from a usable path until a real encrypted
    // datagram is acknowledged on the same endpoint.
    direct_confirmed: bool,
    direct_failures: u8,
    probe_replies: HashMap<SocketAddr, Instant>,
    undelivered: VecDeque<u64>,
    direct_blocked_until: Option<Instant>,
    probing: Option<Instant>,
    probe_at: Instant,
    probes: VecDeque<(u64, SocketAddr, Instant)>,
    pending: VecDeque<Pending>,
    status: PeerStatus,
    replay: ReplayWindow,
}
impl Link {
    fn new(peer: Peer, bridge: impl Into<Arc<UdpSocket>>) -> Self {
        let status = PeerStatus {
            device_id: peer.device_id.to_string(),
            username: peer.username.clone(),
            public_key: peer.public_key.clone(),
            ipv4: peer.ipv4.clone(),
            ipv6: peer.ipv6.clone(),
            path: "idle".into(),
            ..Default::default()
        };
        Self {
            peer,
            bridge: bridge.into(),
            activity: None,
            direct: None,
            direct_confirmed: false,
            direct_failures: 0,
            probe_replies: HashMap::new(),
            undelivered: VecDeque::new(),
            direct_blocked_until: None,
            probing: None,
            probe_at: Instant::now() - Duration::from_secs(5),
            probes: VecDeque::new(),
            pending: VecDeque::new(),
            status,
            replay: ReplayWindow::default(),
        }
    }
    fn touch(&mut self) {
        if self.activity.is_none() {
            self.probing = Some(Instant::now());
        }
        self.activity = Some(Instant::now());
    }
    fn traffic(&mut self, bytes: &[u8]) {
        // WG type 4 with an empty authenticated payload is a 32-byte keepalive.
        // Rekey/probe/keepalive traffic must not keep idle application pairs alive.
        if self.activity.is_none() || (bytes.len() > 32 && bytes.get(..4) == Some(&[4, 0, 0, 0])) {
            self.touch();
        }
    }
    fn can_direct(&self, enabled: bool) -> bool {
        enabled
            && self.peer.enabled
            && self
                .direct_blocked_until
                .is_none_or(|until| until <= Instant::now())
    }

    fn clear_direct(&mut self) {
        self.direct = None;
        self.direct_confirmed = false;
        self.direct_failures = 0;
        self.probe_replies.clear();
        self.probes.clear();
        self.status.latency_ms = None;
        self.probing = None;
        // A delayed direct ACK cannot promote an old path across a toggle,
        // a lease expiration or a cooldown. Keep the ciphertext for repair.
        for pending in &mut self.pending {
            pending.direct = None;
        }
    }

    fn expire(&mut self, enabled: bool) {
        if self.activity.is_some_and(|t| t.elapsed() >= IDLE) {
            self.activity = None;
            self.pending.clear();
            self.clear_direct();
            self.direct_blocked_until = None;
            self.status.path = "idle".into();
        } else if self
            .direct
            .is_some_and(|(_, t)| t.elapsed() > self.direct_lease())
            || ((!enabled || !self.peer.enabled)
                && (self.direct.is_some()
                    || self.probing.is_some()
                    || !self.probes.is_empty()
                    || !self.probe_replies.is_empty()))
        {
            if self.direct.is_some() {
                self.status.fallback_count = self.status.fallback_count.saturating_add(1);
            }
            self.clear_direct();
        }
    }

    fn acknowledge(&mut self, sequence: u64, source: SocketAddr, relay: SocketAddr, enabled: bool) {
        let Some(index) = self.pending.iter().position(|p| p.sequence == sequence) else {
            return;
        };
        let pending = &self.pending[index];
        if source == relay {
            if !pending.relayed {
                return;
            }
        } else {
            // A pair signature authenticates the peer, but neither proves
            // that we sent this frame nor identifies the attempted endpoint.
            if !self.can_direct(enabled)
                || pending.direct != Some(source)
                || self.direct.map(|(ep, _)| ep) != Some(source)
            {
                return;
            }
            self.confirm_direct(source);
        }
        self.pending.remove(index);
    }

    /// Return None for a local send error (no ACK), Some(false) for a replay
    /// that only needs an ACK, and Some(true) after successful WG delivery.
    fn deliver(&mut self, packet: &Packet<'_>, wg_endpoint: SocketAddr) -> Option<bool> {
        let retry = self.undelivered.iter().position(|s| *s == packet.sequence);
        if retry.is_none() && !self.replay.accept(packet.sequence) {
            return Some(false);
        }
        if !self
            .bridge
            .send_to(packet.payload, wg_endpoint)
            .is_ok_and(|n| n == packet.payload.len())
        {
            // Preserve admission for the sender's bounded repair queue even
            // though the replay bitmap has already consumed this sequence.
            if retry.is_none() {
                if self.undelivered.len() == 256 {
                    self.undelivered.pop_front();
                }
                self.undelivered.push_back(packet.sequence);
            }
            return None;
        }
        if let Some(index) = retry {
            self.undelivered.remove(index);
        }
        self.traffic(packet.payload);
        Some(true)
    }

    /// Two distinct probes must round-trip on one endpoint. Keep evidence
    /// per endpoint so interleaved v4 and v6 replies cannot cancel each other.
    fn accept_probe_reply(&mut self, sequence: u64, source: SocketAddr) -> bool {
        let Some(index) = self
            .probes
            .iter()
            .position(|(seq, ep, _)| *seq == sequence && *ep == source)
        else {
            return false;
        };
        let (_, _, sent) = self.probes.remove(index).expect("outstanding probe");
        if !fresh(sequence)
            || sent.elapsed() >= Duration::from_secs(2)
            || !self.peer.candidates.contains(&source)
        {
            return false;
        }
        self.probe_replies
            .retain(|_, at| at.elapsed() < Duration::from_secs(7));
        let previous = self.probe_replies.insert(source, Instant::now());
        if let Some((selected, _)) = self.direct {
            if selected != source {
                return false;
            }
        } else if previous.is_none() {
            return false;
        }
        let new_path = self.direct.is_none();
        self.direct = Some((source, Instant::now()));
        self.status.latency_ms = Some(sent.elapsed().as_millis() as u64);
        self.probing = None;
        self.direct_blocked_until = None;
        // Successful small probes are not evidence that larger DATA packets
        // survived. Only a DATA exchange can reset consecutive repair losses.
        new_path
    }

    fn repair_delay(&self) -> Duration {
        REPAIR_DELAY.max(Duration::from_millis(
            self.status
                .latency_ms
                .unwrap_or(0)
                .saturating_mul(3)
                .saturating_add(40)
                .min(1000),
        ))
    }
    fn direct_lease(&self) -> Duration {
        DIRECT_LEASE.max(Duration::from_millis(
            self.status
                .latency_ms
                .unwrap_or(0)
                .saturating_mul(6)
                .saturating_add(200),
        ))
    }
    fn direct_timeout(&mut self) {
        if self.direct.is_none() {
            return;
        }
        self.direct_failures = self.direct_failures.saturating_add(1);
        if self.direct_failures >= 3 {
            self.clear_direct();
            // Do not immediately promote the same candidate on the next
            // probe. This is deliberately short enough to recover from a
            // real NAT mapping change, but long enough to prevent the UI and
            // traffic path from flapping on transient loss.
            self.direct_blocked_until = Some(Instant::now() + Duration::from_secs(5));
            self.status.fallback_count += 1;
            self.probing = Some(Instant::now());
        }
    }

    fn confirm_direct(&mut self, source: SocketAddr) {
        // A peer can complete hole punching first and send an authenticated
        // DATA/ACK before this side has accepted a PROBED candidate. The
        // packet already passed the pair HMAC and replay checks, so its
        // underlay source is stronger evidence than a probe. Adopt it here so
        // both sides converge on the same direct path instead of leaving the
        // receiver displayed as relay-only.
        self.direct = Some((source, Instant::now()));
        self.direct_confirmed = true;
        self.direct_failures = 0;
        self.direct_blocked_until = None;
        self.probing = None;
    }

    fn display_path(&self, enabled: bool) -> &'static str {
        if self.activity.is_none() {
            "idle"
        } else if self.direct_confirmed && self.direct.is_some() && self.can_direct(enabled) {
            "direct"
        } else if enabled
            && self.peer.enabled
            && (self.direct.is_some()
                || self
                    .probing
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(1500)))
        {
            "probing"
        } else {
            "relay"
        }
    }
}
impl Transport {
    pub fn start(
        enabled: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        wg_port: u16,
        gateway_limits: Arc<RateLimiter>,
    ) -> Result<Self, String> {
        let v4 = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("P2P UDP socket: {e}"))?;
        v4.set_nonblocking(true).map_err(|e| e.to_string())?;
        let v6 = UdpSocket::bind("[::]:0").ok();
        if let Some(socket) = &v6 {
            socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        }
        // Capture and pin the underlay before installing global WireGuard routes.
        let addresses = underlay(&v4, v6.as_ref()).unwrap_or_default();
        let underlay_v4 = v4.try_clone().map_err(|e| e.to_string())?;
        let underlay_v6 = v6
            .as_ref()
            .map(UdpSocket::try_clone)
            .transpose()
            .map_err(|e| e.to_string())?;
        let candidates = Arc::new(Mutex::new(Candidates {
            local: addresses,
            ..Default::default()
        }));
        let observed = Arc::clone(&candidates);
        let statuses = Arc::new(Mutex::new(Vec::new()));
        let output = Arc::clone(&statuses);
        let traffic = Arc::new(Mutex::new(pmman_protocol::TrafficStats::default()));
        let traffic_output = Arc::clone(&traffic);
        let message = Arc::new(Mutex::new("正在同步互联目录".into()));
        let upnp_status = Arc::new(Mutex::new(String::new()));
        let (sender, receiver) = mpsc::sync_channel(2);
        let stopped = Arc::clone(&stop);
        let feature = Arc::clone(&enabled);
        let worker = std::thread::Builder::new()
            .name("p2p-udp".into())
            .spawn(move || {
                run(
                    v4,
                    v6,
                    wg_port,
                    stopped,
                    feature,
                    receiver,
                    output,
                    observed,
                    gateway_limits,
                    traffic_output,
                )
            })
            .map_err(|e| format!("互联传输线程启动失败：{e}"))?;
        #[cfg(windows)]
        let upnp_worker = upnp::start(
            Arc::clone(&enabled),
            Arc::clone(&stop),
            Arc::clone(&candidates),
            Arc::clone(&upnp_status),
        );
        Ok(Self {
            enabled,
            stop,
            statuses,
            traffic,
            message,
            upnp_status,
            sender,
            candidates,
            #[cfg(windows)]
            upnp_worker,
            underlay_v4,
            underlay_v6,
            worker: Some(worker),
        })
    }
    pub fn update(
        &self,
        lease: Option<(Directory, Instant)>,
        bridges: HashMap<Uuid, Arc<UdpSocket>>,
    ) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("互联会话已结束".into());
        }
        self.sender
            .try_send(Update { lease, bridges })
            .map_err(|e| match e {
                mpsc::TrySendError::Disconnected(_) => "互联传输线程已退出".into(),
                mpsc::TrySendError::Full(_) => "互联传输正在处理上次目录变更".into(),
            })
    }

    pub fn candidates(&self) -> Vec<SocketAddr> {
        self.candidates.lock().unwrap().advertised()
    }

    pub fn refresh_underlay(&self) -> Result<(), String> {
        let addresses = underlay(&self.underlay_v4, self.underlay_v6.as_ref())?;
        self.candidates.lock().unwrap().refresh(addresses);
        Ok(())
    }
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        #[cfg(windows)]
        if let Some(worker) = self.upnp_worker.take() {
            // IGD SOAP calls are intentionally isolated from the packet loop,
            // but the third-party sync client can wait up to its HTTP timeout.
            // Detach here so disconnect/revoke never blocks the UI for a
            // broken router; the worker observes `stop`, removes the mapping
            // when the in-flight request returns, and its short lease expires
            // if the process itself is terminated.
            drop(worker);
        }
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.stop();
    }
}

fn send(v4: &UdpSocket, v6: Option<&UdpSocket>, bytes: &[u8], target: SocketAddr) -> bool {
    let socket = if target.is_ipv4() { Some(v4) } else { v6 };
    socket.is_some_and(|s| s.send_to(bytes, target).is_ok_and(|n| n == bytes.len()))
}
fn relay(
    v4: &UdpSocket,
    v6: Option<&UdpSocket>,
    directory: &Directory,
    link: &mut Link,
    bytes: &[u8],
    business: bool,
    rate_limiter: &RateLimiter,
) -> bool {
    let size = datagram_cost(directory.relay_endpoint, bytes.len() + RELAY_HEADER + 32);
    if !rate_limiter.try_take(Direction::Upload, size) {
        return false;
    }
    let packet = encode(
        RELAY,
        directory.device_id,
        link.peer.device_id,
        unix_ms(),
        bytes,
        &directory.relay_token,
    );
    if packet.is_empty() || !send(v4, v6, &packet, directory.relay_endpoint) {
        return false;
    }
    if business {
        link.status.relay_tx_bytes = link
            .status
            .relay_tx_bytes
            .saturating_add(Packet::parse(bytes).map_or(0, |p| p.payload.len() as u64));
    }
    true
}

/// A gateway may be unrelated to the selected relay. The two traffic
/// classes share tokens only when the master identifies the same node.
fn relay_budget(
    directory: &Directory,
    gateway: &Arc<RateLimiter>,
    separate: &Arc<RateLimiter>,
) -> Arc<RateLimiter> {
    let shared = !directory.node_id.is_empty() && directory.node_id == directory.relay_node_id;
    let budget = if shared { gateway } else { separate };
    budget.set_limits(directory.relay_rate_limit);
    Arc::clone(budget)
}

#[allow(clippy::too_many_arguments)]
fn run(
    v4: UdpSocket,
    v6: Option<UdpSocket>,
    wg_port: u16,
    stop: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    updates: mpsc::Receiver<Update>,
    statuses: Arc<Mutex<Vec<PeerStatus>>>,
    candidates: Arc<Mutex<Candidates>>,
    gateway_limits: Arc<RateLimiter>,
    traffic: Arc<Mutex<pmman_protocol::TrafficStats>>,
) {
    let separate_relay = RateLimiter::new(NodeRateLimit::default());
    let mut rate_limiter = Arc::clone(&separate_relay);
    let mut directory: Option<(Directory, Instant)> = None;
    let mut links: HashMap<Uuid, Link> = HashMap::new();
    let mut retired = pmman_protocol::TrafficStats::default();
    let mut buffer = [0u8; MAX_DATAGRAM + 1];
    let mut sequence = unix_ms();
    let mut register_at = Instant::now() - Duration::from_secs(5);
    let mut register_sequence = 0;
    let mut publish_at = Instant::now();
    let wg_endpoint: SocketAddr = ([127, 0, 0, 1], wg_port).into();
    while !stop.load(Ordering::Acquire) {
        while let Ok(update) = updates.try_recv() {
            let Some((mut next, valid_until)) =
                update.lease.filter(|(_, until)| *until > Instant::now())
            else {
                for (_, link) in links.drain() {
                    retired.accumulate(link_traffic(&link.status));
                }
                directory = None;
                statuses.lock().unwrap().clear();
                *traffic.lock().unwrap() = retired;
                continue;
            };
            if directory
                .as_ref()
                .is_none_or(|(_, until)| *until != valid_until)
            {
                rate_limiter = relay_budget(&next, &gateway_limits, &separate_relay);
            }
            if directory.as_ref().is_none_or(|(d, _)| {
                d.relay_endpoint != next.relay_endpoint || d.relay_token != next.relay_token
            }) {
                register_at = Instant::now() - Duration::from_secs(5);
            }
            // A persistent socket belongs to exactly one validated binding.
            // Build the new map in linear time and retain replay state only
            // for peers whose key, secret and bridge are unchanged.
            let mut retained = HashMap::with_capacity(update.bridges.len());
            for peer in next.peers.drain(..) {
                let id = peer.device_id;
                let Some(bridge) = update.bridges.get(&id) else {
                    continue;
                };
                let mut link = match links.remove(&id) {
                    Some(mut old)
                        if Arc::ptr_eq(&old.bridge, bridge)
                            && old.peer.public_key == peer.public_key
                            && old.peer.secret == peer.secret =>
                    {
                        if old.peer.username != peer.username {
                            old.status.username.clone_from(&peer.username);
                        }
                        old.peer = peer;
                        old
                    }
                    prior => {
                        if let Some(prior) = prior {
                            retired.accumulate(link_traffic(&prior.status));
                        }
                        Link::new(peer, Arc::clone(bridge))
                    }
                };
                link.expire(enabled.load(Ordering::Acquire));
                retained.insert(id, link);
            }
            for (_, link) in links.drain() {
                retired.accumulate(link_traffic(&link.status));
            }
            links = retained;
            directory = Some((next, valid_until));
        }
        // A slow master or hung reconciliation cannot keep an old pair
        // authorized. This check belongs in the datagram worker itself.
        if directory
            .as_ref()
            .is_some_and(|(_, until)| *until <= Instant::now())
        {
            for (_, link) in links.drain() {
                retired.accumulate(link_traffic(&link.status));
            }
            directory = None;
            statuses.lock().unwrap().clear();
            *traffic.lock().unwrap() = retired;
        }
        let Some((d, valid_until)) = directory.as_ref() else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        if register_at.elapsed() >= Duration::from_secs(2) {
            let seq = unix_ms();
            let registration = encode(REGISTER, d.device_id, Uuid::nil(), seq, &[], &d.relay_token);
            if rate_limiter.try_take(
                Direction::Upload,
                datagram_cost(d.relay_endpoint, registration.len()),
            ) && send(&v4, v6.as_ref(), &registration, d.relay_endpoint)
            {
                register_sequence = seq;
                register_at = Instant::now();
            } else {
                register_at = Instant::now() - Duration::from_millis(1900);
            }
        }
        for socket in std::iter::once(&v4).chain(v6.iter()) {
            for _ in 0..256 {
                if stop.load(Ordering::Acquire) || *valid_until <= Instant::now() {
                    break;
                }
                let Ok((n, source)) = socket.recv_from(&mut buffer) else {
                    break;
                };
                let bytes = &buffer[..n];
                let Some(header) = Packet::parse(bytes) else {
                    continue;
                };
                if header.kind == REGISTERED
                    && header.src.is_nil()
                    && source == d.relay_endpoint
                    && header.dst == d.device_id
                {
                    if let Some(packet) = Packet::verify(bytes, &d.relay_token).filter(|p| {
                        p.sequence == register_sequence
                            && rate_limiter
                                .try_take(Direction::Download, datagram_cost(source, bytes.len()))
                    }) {
                        if let Ok(endpoint) = std::str::from_utf8(packet.payload)
                            .unwrap_or("")
                            .parse::<SocketAddr>()
                        {
                            if valid_candidate(endpoint) {
                                candidates.lock().unwrap().reflected = Some(endpoint);
                            }
                        }
                    }
                    continue;
                }
                if header.dst != d.device_id {
                    continue;
                }
                let Some(link) = links.get_mut(&header.src) else {
                    continue;
                };
                let via_relay = source == d.relay_endpoint;
                if !via_relay && !link.can_direct(enabled.load(Ordering::Acquire)) {
                    continue;
                }
                let Some(packet) = Packet::verify(bytes, &link.peer.secret) else {
                    continue;
                };
                if packet.kind != DATA && !packet.payload.is_empty() {
                    continue;
                }
                // Charge authenticated relay traffic once, including its
                // control frames. A denied DATA is still eligible for repair.
                if via_relay
                    && !rate_limiter
                        .try_take(Direction::Download, datagram_cost(source, bytes.len()))
                {
                    continue;
                }
                match packet.kind {
                    DATA => {
                        if !(4..=1500).contains(&packet.payload.len()) {
                            continue;
                        }
                        let Some(delivered) = link.deliver(&packet, wg_endpoint) else {
                            continue;
                        };
                        let ack = encode(
                            ACK,
                            d.device_id,
                            link.peer.device_id,
                            packet.sequence,
                            &[],
                            &link.peer.secret,
                        );
                        if via_relay {
                            if delivered {
                                link.status.relay_rx_bytes = link
                                    .status
                                    .relay_rx_bytes
                                    .saturating_add(packet.payload.len() as u64);
                            }
                            relay(&v4, v6.as_ref(), d, link, &ack, false, &rate_limiter);
                        } else {
                            let sent = link.can_direct(enabled.load(Ordering::Acquire))
                                && send(&v4, v6.as_ref(), &ack, source);
                            if delivered {
                                link.status.direct_rx_bytes = link
                                    .status
                                    .direct_rx_bytes
                                    .saturating_add(packet.payload.len() as u64);
                                if sent {
                                    link.confirm_direct(source);
                                }
                            }
                        }
                    }
                    ACK => link.acknowledge(
                        packet.sequence,
                        source,
                        d.relay_endpoint,
                        enabled.load(Ordering::Acquire),
                    ),
                    WAKE if via_relay && fresh(packet.sequence) && link.activity.is_none() => {
                        link.touch();
                    }
                    PROBE if !via_relay && fresh(packet.sequence) => {
                        let response = encode(
                            PROBED,
                            d.device_id,
                            link.peer.device_id,
                            packet.sequence,
                            &[],
                            &link.peer.secret,
                        );
                        send(&v4, v6.as_ref(), &response, source);
                    }
                    PROBED if !via_relay && link.accept_probe_reply(packet.sequence, source) => {
                        // The first handshake can still be in the relay queue.
                        // Retry that same sequence on the candidate immediately.
                        for pending in &mut link.pending {
                            if pending.direct.is_none()
                                && enabled.load(Ordering::Acquire)
                                && send(&v4, v6.as_ref(), &pending.packet, source)
                            {
                                pending.direct = Some(source);
                                pending.sent = Instant::now();
                                link.status.direct_tx_bytes =
                                    link.status.direct_tx_bytes.saturating_add(
                                        Packet::parse(&pending.packet)
                                            .map_or(0, |p| p.payload.len() as u64),
                                    );
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for link in links.values_mut() {
            if stop.load(Ordering::Acquire) || *valid_until <= Instant::now() {
                break;
            }
            link.expire(enabled.load(Ordering::Acquire));
            for _ in 0..64 {
                let Ok((n, source)) = link.bridge.recv_from(&mut buffer) else {
                    break;
                };
                if source != wg_endpoint || !(4..=1500).contains(&n) {
                    continue;
                }
                let first = link.activity.is_none();
                link.traffic(&buffer[..n]);
                sequence = sequence.wrapping_add(1);
                let packet = encode(
                    DATA,
                    d.device_id,
                    link.peer.device_id,
                    sequence,
                    &buffer[..n],
                    &link.peer.secret,
                );
                let direct = link.direct.map(|(ep, _)| ep).filter(|ep| {
                    link.can_direct(enabled.load(Ordering::Acquire))
                        && send(&v4, v6.as_ref(), &packet, *ep)
                });
                let relayed = if direct.is_some() {
                    link.status.direct_tx_bytes =
                        link.status.direct_tx_bytes.saturating_add(n as u64);
                    false
                } else {
                    relay(&v4, v6.as_ref(), d, link, &packet, true, &rate_limiter)
                };
                if link.pending.len() >= 256 {
                    if let Some(old) = link.pending.pop_front() {
                        relay(&v4, v6.as_ref(), d, link, &old.packet, true, &rate_limiter);
                    }
                }
                link.pending.push_back(Pending {
                    sequence,
                    packet,
                    sent: Instant::now(),
                    direct,
                    relayed,
                    attempts: 0,
                });
                if first {
                    let wake = encode(
                        WAKE,
                        d.device_id,
                        link.peer.device_id,
                        unix_ms(),
                        &[],
                        &link.peer.secret,
                    );
                    relay(&v4, v6.as_ref(), d, link, &wake, false, &rate_limiter);
                }
            }
            while link
                .pending
                .front()
                .is_some_and(|p| p.sent.elapsed() >= link.repair_delay())
            {
                let mut pending = link.pending.pop_front().unwrap();
                pending.relayed |= relay(
                    &v4,
                    v6.as_ref(),
                    d,
                    link,
                    &pending.packet,
                    true,
                    &rate_limiter,
                );
                if pending.direct.is_some() && pending.direct == link.direct.map(|(ep, _)| ep) {
                    link.direct_timeout();
                }
                pending.direct = None;
                pending.attempts += 1;
                pending.sent = Instant::now();
                if pending.attempts < 25 {
                    link.pending.push_back(pending);
                }
            }
            if link.activity.is_some() && link.can_direct(enabled.load(Ordering::Acquire)) {
                let delay = if link.direct.is_some()
                    || link
                        .probing
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(1500))
                {
                    Duration::from_millis(200)
                } else {
                    Duration::from_secs(5)
                };
                if link.probe_at.elapsed() >= delay {
                    for endpoint in &link.peer.candidates {
                        let seq = unix_ms();
                        let probe = encode(
                            PROBE,
                            d.device_id,
                            link.peer.device_id,
                            seq,
                            &[],
                            &link.peer.secret,
                        );
                        if *endpoint != d.relay_endpoint
                            && send(&v4, v6.as_ref(), &probe, *endpoint)
                        {
                            link.probes.push_back((seq, *endpoint, Instant::now()));
                        }
                    }
                    link.probes
                        .retain(|(_, _, t)| t.elapsed() < Duration::from_secs(2));
                    link.probe_at = Instant::now();
                }
            }
        }
        if publish_at.elapsed() >= Duration::from_millis(200) {
            let feature = enabled.load(Ordering::Acquire);
            let mut totals = retired;
            let mut output = Vec::with_capacity(links.len());
            for link in links.values() {
                totals.accumulate(link_traffic(&link.status));
                let mut status = link.status.clone();
                status.path = link.display_path(feature).into();
                if link.can_direct(feature) {
                    status.direct_endpoint = link.direct.map(|(ep, _)| ep.to_string());
                } else {
                    status.latency_ms = None;
                }
                status.last_activity_ms = link.activity.map(|t| t.elapsed().as_millis() as u64);
                output.push(status);
            }
            *traffic.lock().unwrap() = totals;
            output.sort_by(|a, b| a.device_id.cmp(&b.device_id));
            *statuses.lock().unwrap() = output;
            publish_at = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    statuses.lock().unwrap().clear();
}

fn link_traffic(status: &PeerStatus) -> pmman_protocol::TrafficStats {
    pmman_protocol::TrafficStats {
        p2p_direct_tx_bytes: status.direct_tx_bytes,
        p2p_direct_rx_bytes: status.direct_rx_bytes,
        p2p_relay_tx_bytes: status.relay_tx_bytes,
        p2p_relay_rx_bytes: status.relay_rx_bytes,
        ..Default::default()
    }
}

#[cfg(windows)]
fn underlay(v4: &UdpSocket, v6: Option<&UdpSocket>) -> Result<Vec<SocketAddr>, String> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, IP_UNICAST_IF,
    };
    #[derive(serde::Deserialize)]
    struct Interface {
        index: u32,
        address: String,
        family: u8,
    }
    let command="$r=@();foreach($f in @(4,6)){$prefix=if($f -eq 4){'0.0.0.0/0'}else{'::/0'};$route=Get-NetRoute -DestinationPrefix $prefix -ErrorAction SilentlyContinue | Where-Object {$_.InterfaceAlias -notlike '*pmman*'} | Sort-Object RouteMetric | Select-Object -First 1;if($route){Get-NetIPAddress -InterfaceIndex $route.InterfaceIndex -ErrorAction SilentlyContinue | Where-Object {$_.AddressState -eq 'Preferred' -and $_.IPAddress -notlike 'fe80:*'} | ForEach-Object {$r+=@{index=$route.InterfaceIndex;address=$_.IPAddress;family=$f}}}};ConvertTo-Json -InputObject @($r) -Compress";
    let output = crate::command_output_timeout(
        super::hidden_command("powershell.exe").args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            command,
        ]),
        std::time::Duration::from_secs(5),
    )
    .map_err(|e| e.to_string())?;
    let interfaces: Vec<Interface> =
        serde_json::from_slice(&output.stdout).map_err(|e| format!("读取公网接口失败：{e}"))?;
    let mut result = Vec::new();
    for item in interfaces {
        let Ok(ip) = item.address.parse::<IpAddr>() else {
            continue;
        };
        if (item.family == 4) != ip.is_ipv4() {
            continue;
        }
        let socket = if item.family == 4 { Some(v4) } else { v6 };
        let Some(socket) = socket else {
            continue;
        };
        let index = if item.family == 4 {
            item.index.to_be()
        } else {
            item.index
        };
        let (level, option) = if item.family == 4 {
            (IPPROTO_IP, IP_UNICAST_IF)
        } else {
            (IPPROTO_IPV6, IPV6_UNICAST_IF)
        };
        if unsafe {
            setsockopt(
                socket.as_raw_socket() as usize,
                level,
                option,
                (&index as *const u32).cast(),
                4,
            )
        } != 0
        {
            // P2P is an enhancement. A transient interface race (for example
            // while Windows is bringing up Wi-Fi) must not prevent the normal
            // WireGuard/relay connection; refresh_underlay will retry later.
            continue;
        }
        let endpoint = SocketAddr::new(ip, socket.local_addr().map_err(|e| e.to_string())?.port());
        if valid_candidate(endpoint) && result.len() < 15 {
            result.push(endpoint);
        }
    }
    Ok(result)
}
#[cfg(not(windows))]
fn underlay(_: &UdpSocket, _: Option<&UdpSocket>) -> Result<Vec<SocketAddr>, String> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests;
