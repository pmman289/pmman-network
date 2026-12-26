use crate::limiter::{datagram_cost, Direction, RateLimitCancellation, RateLimiter};
use std::{
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Keep node transport diagnostics next to the route diagnostics. This file
/// is intentionally append-only and never records credentials or packet data.
pub(crate) fn proxy_log(message: &str) {
    crate::diagnostics::log("node-proxy", message);
}

/// A loopback UDP endpoint used only by the PMMan WireGuard peer. It limits
/// the selected node path in both directions; P2P peers use another endpoint
/// and never pass through this proxy.
pub struct NodeProxy {
    endpoint: SocketAddr,
    sockets: Arc<ProxySockets>,
    workers: Vec<JoinHandle<()>>,
}

struct ProxySockets {
    local: UdpSocket,
    underlay: UdpSocket,
    wireguard: SocketAddr,
    remote: SocketAddr,
    remote_port: AtomicU16,
    limits: Arc<RateLimiter>,
    stop: RateLimitCancellation,
}

fn reserve_proxy_port(address: &str, wireguard_port: u16) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind(address)?;
    if socket.local_addr()?.port() == wireguard_port {
        // Keep the conflicting ephemeral port reserved until a replacement
        // has been acquired. The WireGuard service starts after this proxy.
        UdpSocket::bind(address)
    } else {
        Ok(socket)
    }
}

impl NodeProxy {
    pub fn start(
        remote_endpoint: &str,
        wireguard_port: u16,
        limits: Arc<RateLimiter>,
    ) -> Result<Self, String> {
        if wireguard_port == 0 {
            return Err("WireGuard 本地端口无效".into());
        }
        let addresses = remote_endpoint
            .to_socket_addrs()
            .map_err(|error| format!("节点地址解析失败：{error}"))?
            .collect::<Vec<_>>();
        let remote = choose_remote_endpoint(addresses)
            .ok_or_else(|| "节点地址没有可用解析结果".to_string())?;
        let local = reserve_proxy_port("127.0.0.1:0", wireguard_port)
            .map_err(|error| format!("节点限速代理启动失败：{error}"))?;
        // Only the WireGuard-facing end is bound to loopback. The underlay
        // socket must follow the physical adapter of the selected IP family.
        let bind_address = if remote.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        #[cfg(test)]
        let bind_address = if remote.ip().is_loopback() {
            if remote.is_ipv4() {
                "127.0.0.1:0"
            } else {
                "[::1]:0"
            }
        } else {
            bind_address
        };
        let underlay = reserve_proxy_port(bind_address, wireguard_port)
            .map_err(|error| format!("节点外层 UDP 端口启动失败：{error}"))?;
        let index = underlay_index(remote.is_ipv4())?;
        pin_underlay(&underlay, remote.is_ipv4(), index)?;
        Self::with_sockets(
            local,
            underlay,
            remote,
            SocketAddr::from(([127, 0, 0, 1], wireguard_port)),
            limits,
        )
    }

    fn with_sockets(
        local: UdpSocket,
        underlay: UdpSocket,
        remote: SocketAddr,
        wireguard: SocketAddr,
        limits: Arc<RateLimiter>,
    ) -> Result<Self, String> {
        local.set_nonblocking(true).map_err(|e| e.to_string())?;
        underlay.set_nonblocking(true).map_err(|e| e.to_string())?;
        let endpoint = local.local_addr().map_err(|e| e.to_string())?;
        if endpoint == wireguard {
            return Err("节点代理端口与 WireGuard 端口发生冲突".into());
        }
        let outer = underlay.local_addr().map_err(|e| e.to_string())?;
        proxy_log(&format!(
            "start remote={remote} local={endpoint} wireguard_port={} underlay={outer}",
            wireguard.port()
        ));
        let sockets = Arc::new(ProxySockets {
            local,
            underlay,
            wireguard,
            remote,
            remote_port: AtomicU16::new(remote.port()),
            limits,
            stop: RateLimitCancellation::default(),
        });
        // Construct the owner before spawning. If the second worker cannot
        // start, Drop cancels and joins the first before returning the error.
        let mut proxy = Self {
            endpoint,
            sockets,
            workers: Vec::with_capacity(2),
        };
        for (label, direction) in [
            ("upload", Direction::Upload),
            ("download", Direction::Download),
        ] {
            let sockets = Arc::clone(&proxy.sockets);
            let worker = std::thread::Builder::new()
                .name(format!("node-{label}"))
                .spawn(move || sockets.forward(direction, label))
                .map_err(|e| format!("节点代理转发线程启动失败：{e}"))?;
            proxy.workers.push(worker);
        }
        Ok(proxy)
    }

    pub fn endpoint(&self) -> SocketAddr {
        self.endpoint
    }

    /// MTU probes use the public endpoint outside the WireGuard tunnel.
    pub fn remote_endpoint(&self) -> SocketAddr {
        self.sockets.remote
    }

    pub fn gateway_limits(&self) -> Arc<RateLimiter> {
        Arc::clone(&self.sockets.limits)
    }

    pub fn set_limits(&self, limits: pmman_protocol::NodeRateLimit) {
        self.sockets.limits.set_limits(limits);
    }

    pub fn limits(&self) -> pmman_protocol::NodeRateLimit {
        self.sockets.limits.limits()
    }

    pub fn refresh_underlay(&self) -> Result<(), String> {
        self.underlay_refresh()()
    }

    /// A slow adapter lookup must neither hold the heartbeat's session lock
    /// nor keep the old UDP ports alive after disconnect. The weak reference
    /// always identifies the original socket pair across a reconnect.
    pub fn underlay_refresh(&self) -> impl FnOnce() -> Result<(), String> + Send + 'static {
        let sockets = Arc::downgrade(&self.sockets);
        let ipv4 = self.sockets.remote.is_ipv4();
        move || {
            if sockets.strong_count() == 0 {
                return Ok(());
            }
            let index = underlay_index(ipv4);
            let Some(sockets) = sockets.upgrade() else {
                return Ok(());
            };
            if sockets.stop.is_cancelled() {
                return Ok(());
            }
            let result = index.and_then(|index| pin_underlay(&sockets.underlay, ipv4, index));
            if let Err(error) = &result {
                proxy_log(&format!("refresh_underlay_failed error={error}"));
            }
            result
        }
    }
}

/// A node hostname can have both A and AAAA records.  The WireGuard tunnel
/// itself uses the loopback proxy endpoint, so the proxy is responsible for
/// choosing the real underlay.  Prefer IPv4 when both families are available:
/// on Windows an IPv6 default route may exist while the particular public
/// IPv6 path is filtered or asymmetric.  Selecting the first resolver result
/// made the connection outcome depend on DNS answer order.  IPv6-only hosts
/// still use the IPv6 result.
fn choose_remote_endpoint(mut addresses: Vec<SocketAddr>) -> Option<SocketAddr> {
    addresses.retain(|address| {
        let ip = address.ip();
        address.port() != 0
            && !ip.is_multicast()
            && !ip.is_unspecified()
            && !matches!(ip, std::net::IpAddr::V4(ip) if ip.is_broadcast())
    });
    addresses.sort_by_key(|address| if address.is_ipv4() { 0 } else { 1 });
    addresses.into_iter().next()
}

impl Drop for NodeProxy {
    fn drop(&mut self) {
        self.sockets.stop.cancel();
        for worker in &self.workers {
            worker.thread().unpark();
        }
        for worker in self.workers.drain(..) {
            if worker.join().is_err() {
                proxy_log("worker_panicked");
            }
        }
    }
}

impl ProxySockets {
    /// One consumer per direction preserves UDP order and charges each packet
    /// exactly once. The other direction keeps running during token waits.
    fn forward(&self, direction: Direction, label: &str) {
        let (reader, writer) = match direction {
            Direction::Upload => (&self.local, &self.underlay),
            Direction::Download => (&self.underlay, &self.local),
        };
        let mut buffer = [0u8; 65535];
        let mut packets = 0u64;
        let mut errors = 0u64;
        let mut next_error_log = Instant::now();
        while !self.stop.is_cancelled() {
            let (size, source) = match reader.recv_from(&mut buffer) {
                Ok(datagram) => datagram,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    if e.kind() != std::io::ErrorKind::WouldBlock {
                        errors += 1;
                        if Instant::now() >= next_error_log {
                            proxy_log(&format!("{label}_receive_failed error={e} packets={packets} errors={errors}"));
                            next_error_log = Instant::now() + Duration::from_secs(2);
                        }
                    }
                    std::thread::park_timeout(Duration::from_millis(2));
                    continue;
                }
            };
            let allowed = match direction {
                Direction::Upload => source == self.wireguard,
                // Preserve the supported case of NAT reassigning the port.
                // The IP address always stays pinned to the resolved node.
                Direction::Download => source.ip() == self.remote.ip() && source.port() != 0,
            };
            if !allowed || size == 0 {
                continue;
            }
            if !self
                .limits
                .wait_take(direction, datagram_cost(self.remote, size), &self.stop)
                || self.stop.is_cancelled()
            {
                break;
            }
            let destination = match direction {
                Direction::Upload => {
                    let mut remote = self.remote;
                    remote.set_port(self.remote_port.load(Ordering::Acquire));
                    remote
                }
                Direction::Download => self.wireguard,
            };
            match writer.send_to(&buffer[..size], destination) {
                Ok(_) => {
                    packets += 1;
                    if matches!(direction, Direction::Download) {
                        self.remote_port.store(source.port(), Ordering::Release);
                    }
                }
                Err(error) => {
                    errors += 1;
                    if Instant::now() >= next_error_log {
                        proxy_log(&format!("{label}_send_failed remote={} error={error} packets={packets} errors={errors}", self.remote));
                        next_error_log = Instant::now() + Duration::from_secs(2);
                    }
                }
            }
        }
        proxy_log(&format!(
            "stopped {label}_packets={packets} {label}_errors={errors}"
        ));
    }
}

// Unit tests use loopback fake nodes: pinning those sockets to a physical
// Windows interface makes them unreachable. Real underlay binding is covered
// by the separate public-network acceptance, not the loopback fixture.
#[cfg(all(windows, not(test)))]
fn underlay_index(ipv4: bool) -> Result<u32, String> {
    #[derive(serde::Deserialize)]
    struct Interface {
        index: u32,
        family: u8,
    }

    let command = "$r=@();foreach($f in @(4,6)){$prefix=if($f -eq 4){'0.0.0.0/0'}else{'::/0'};$route=Get-NetRoute -DestinationPrefix $prefix -ErrorAction SilentlyContinue | Where-Object {$_.InterfaceAlias -notlike '*pmman*' -and $_.State -eq 'Alive'} | Sort-Object RouteMetric | Select-Object -First 1;if($route){$r+=@{index=[uint32]$route.InterfaceIndex;family=$f}}};ConvertTo-Json -InputObject @($r) -Compress";
    let output = crate::command_output_timeout(
        crate::hidden_command("powershell.exe").args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            command,
        ]),
        std::time::Duration::from_secs(5),
    )
    .map_err(|error| format!("读取物理出口失败：{error}"))?;
    if !output.status.success() {
        return Err("读取物理出口失败".into());
    }
    let interfaces: Vec<Interface> = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("解析物理出口失败：{error}"))?;
    let family = if ipv4 { 4 } else { 6 };
    interfaces
        .into_iter()
        .find(|interface| interface.family == family && interface.index > 0)
        .map(|interface| interface.index)
        .ok_or_else(|| format!("没有可用的物理 IPv{family} 出口"))
}

#[cfg(all(windows, not(test)))]
fn pin_underlay(socket: &UdpSocket, ipv4: bool, index: u32) -> Result<(), String> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, IP_UNICAST_IF,
    };
    let (level, option, index) = if ipv4 {
        (IPPROTO_IP, IP_UNICAST_IF, index.to_be())
    } else {
        (IPPROTO_IPV6, IPV6_UNICAST_IF, index)
    };
    let status = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            level,
            option,
            (&index as *const u32).cast(),
            4,
        )
    };
    if status != 0 {
        return Err(format!(
            "绑定节点外层 UDP 出口失败：{}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(any(not(windows), test))]
fn underlay_index(_: bool) -> Result<u32, String> {
    Ok(1)
}

#[cfg(any(not(windows), test))]
fn pin_underlay(_: &UdpSocket, _: bool, _: u32) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests;
