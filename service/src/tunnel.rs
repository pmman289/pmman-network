//! Windows tunnel resource ownership, handshake, heartbeat and teardown.
use super::*;

impl TunnelManager {
    pub(super) fn from_environment() -> Self {
        let tunnel_name = env::var("PMMAN_WG_TUNNEL_NAME")
            .ok()
            .filter(|value| {
                (1..=32).contains(&value.len())
                    && value
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
            })
            .unwrap_or_else(|| "pmman-client".into());
        Self {
            connect_cancelled: AtomicBool::new(false),
            session_gate: Arc::new(Mutex::new(())),
            p2p: Arc::new(Mutex::new(None)),
            p2p_enabled: Arc::new(AtomicBool::new(false)),
            tunnel_name: tunnel_name.clone(),
            active_config: Arc::new(Mutex::new(None)),
            heartbeat_stop: Arc::new(Mutex::new(None)),
            node_proxy: Arc::new(Mutex::new(None)),
            dns_forwarder: Arc::new(Mutex::new(None)),
            routes: Arc::new(route_manager::RouteManager::new(tunnel_name.clone())),
            remote_revoked: Arc::new(AtomicBool::new(false)),
            auth_expired: Arc::new(AtomicBool::new(false)),
            cleanup_pending: AtomicBool::new(false),
            authorization_lost: AtomicBool::new(false),
            revoke_notice: Arc::new(Mutex::new(None)),
            pending_revokes: Mutex::new(Vec::new()),
            traffic: Arc::new(Mutex::new(TrafficStats::default())),
        }
    }

    pub(super) fn sync_port_forward_firewall(
        &self,
        forwards: &[PortForwardView],
    ) -> Result<(), String> {
        let device_id = self
            .active_config
            .lock()
            .expect("tunnel state poisoned")
            .as_ref()
            .map(|config| config.device_id.clone());
        let owned = device_id
            .as_deref()
            .map(|device_id| {
                forwards
                    .iter()
                    .filter(|forward| forward.device_id == device_id)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        sync_windows_port_forward_firewall(&self.tunnel_name, &owned)
    }

    pub(super) fn wireguard_cli() -> PathBuf {
        env::var_os("PMMAN_WG_CLI")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| {
                [
                    PathBuf::from(r"C:\Program Files\WireGuard\wg.exe"),
                    PathBuf::from(r"C:\Program Files (x86)\WireGuard\wg.exe"),
                ]
                .into_iter()
                .find(|path| path.is_file())
            })
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\WireGuard\wg.exe"))
    }

    pub(super) fn wireguard_exe() -> PathBuf {
        env::var_os("PMMAN_WG_EXE")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| {
                [
                    PathBuf::from(r"C:\Program Files\WireGuard\wireguard.exe"),
                    PathBuf::from(r"C:\Program Files (x86)\WireGuard\wireguard.exe"),
                ]
                .into_iter()
                .find(|path| path.is_file())
            })
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\WireGuard\wireguard.exe"))
    }

    pub(super) fn command_detail(output: &std::process::Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !stderr.is_empty() {
            stderr
        } else {
            stdout
        }
    }

    pub(super) fn run_wg(&self, args: &[&str]) -> Result<std::process::Output, String> {
        command_output_timeout(
            hidden_command(Self::wireguard_cli()).args(args),
            std::time::Duration::from_secs(4),
        )
        .map_err(|error| {
            format!("无法启动 WireGuard 命令行工具，请确认已安装 WireGuard for Windows：{error}")
        })
    }

    pub(super) fn generate_keypair(&self) -> Result<(String, String), String> {
        let private_output = self.run_wg(&["genkey"])?;
        if !private_output.status.success() {
            return Err(format!(
                "WireGuard 私钥生成失败：{}",
                Self::command_detail(&private_output)
            ));
        }
        let private_key = String::from_utf8_lossy(&private_output.stdout)
            .trim()
            .to_string();
        if private_key.is_empty() {
            return Err("WireGuard 私钥生成结果为空".into());
        }

        let public_output = command_output_with_input(
            hidden_command(Self::wireguard_cli()).arg("pubkey"),
            std::time::Duration::from_secs(4),
            Some(private_key.as_bytes()),
        )
        .map_err(|e| format!("WireGuard 公钥计算未完成：{e}"))?;
        if !public_output.status.success() {
            return Err("WireGuard 公钥计算失败".into());
        }
        let public_key = String::from_utf8_lossy(&public_output.stdout)
            .trim()
            .to_string();
        if public_key.is_empty() {
            return Err("WireGuard 公钥计算结果为空".into());
        }
        Ok((private_key, public_key))
    }

    pub(super) fn apply(
        self: &Arc<Self>,
        session: &AuthSession,
        connection_auth: session::ConnectionAuth,
        node: &NodeInfo,
        ipv4_mode: &str,
        ipv6_mode: &str,
        progress: &Mutex<ClientSnapshot>,
    ) -> Result<Established, String> {
        #[cfg(not(windows))]
        {
            return Err("真实 WireGuard 客户端仅支持 Windows；请在 Windows 上运行客户端".into());
        }
        #[cfg(windows)]
        {
            let _session = self.session_gate.lock().expect("session gate poisoned");
            if self.cleanup_pending.load(Ordering::Acquire) {
                return Err("上次隧道清理未完成，请先重试清理".into());
            }
            self.authorization_lost.store(false, Ordering::Release);
            *self.revoke_notice.lock().expect("notice state poisoned") = None;
            self.remote_revoked.store(false, Ordering::Release);
            self.auth_expired.store(false, Ordering::Release);
            if self
                .active_config
                .lock()
                .expect("tunnel state poisoned")
                .is_some()
            {
                return Err("WireGuard 隧道已经存在".into());
            }
            // Recover routes left by a previous failed replacement while the
            // old interface still exists, then remove the old tunnel.
            self.routes.clear()?;
            self.uninstall_and_wait()?;

            let reservation =
                std::net::UdpSocket::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
            let wg_port = reservation.local_addr().map_err(|e| e.to_string())?.port();
            drop(reservation);
            let (private_key, public_key) = self.generate_keypair()?;
            let master_url = control_plane_url()?;
            let assigned = connection_retry::run(
                std::time::Duration::from_secs(90),
                std::time::Duration::from_secs(2),
                &self.connect_cancelled,
                |remaining| {
                    control_plane_config(
                        &master_url,
                        &session.token,
                        &RegisterRequest {
                            node_id: node_physical_id(node),
                            entry_id: (!node.entry_id.is_empty()).then_some(node_entry_id(node)),
                            public_key: &public_key,
                            ipv4_mode,
                            ipv6_mode,
                            split_route_source: split_routes::SOURCE,
                        },
                        remaining.min(std::time::Duration::from_secs(12)),
                    )
                },
                |attempt, elapsed| {
                    let mut shared = progress.lock().expect("service state poisoned");
                    shared.connection_waiting_cleanup = true;
                    if !self.connect_cancelled.load(Ordering::Acquire) {
                        shared.message = connection_retry::WAIT_MESSAGE.into();
                    }
                    diagnostics::log(
                        "connection",
                        &format!(
                            "address_cleanup_wait attempt={attempt} elapsed_ms={}",
                            elapsed.as_millis()
                        ),
                    );
                },
            );
            // Serialize the cancellation decision with CancelConnect. A successful
            // registration arriving after cancellation must be revoked, not installed.
            let cancelled = {
                let mut shared = progress.lock().expect("service state poisoned");
                shared.connection_waiting_cleanup = false;
                shared.message = "正在建立安全连接…".into();
                self.connect_cancelled.load(Ordering::Acquire)
            };
            let assigned = connection_retry::finish(assigned, cancelled, |config| {
                revoke_on_master(&master_url, &session.token, &config.device_id, &public_key)
            })?;
            let setup = tunnel_setup::Setup {
                manager: self,
                config: &assigned,
                token: &session.token,
                public_key: &public_key,
                private_key: &private_key,
                listen_port: wg_port,
            };
            let lease = lease::DeviceLease {
                master_url: master_url.clone(),
                device_id: assigned.device_id.clone(),
                public_key: public_key.clone(),
                config_version: assigned.config_version,
                auth: connection_auth.clone(),
            };
            let result = tunnel_setup::validate_assignment(&assigned, node, (ipv4_mode, ipv6_mode))
                .and_then(|_| lease.during_setup(|| setup.install()));
            let tunnel_setup::ReadyTunnel {
                file,
                stop,
                proxy,
                transport,
                resolver: dns_forwarder,
                details,
                allowed_ips,
                route_count,
                dns_servers,
            } = match result {
                Ok((ready, limit)) => {
                    ready.proxy.set_limits(limit);
                    ready
                }
                Err(error) => {
                    // This is the only path out after successful registration.
                    // Always clean both route and SCM resources, even after a
                    // partial or timed out installer, and revoke the exact key.
                    let mut failures = vec![error];
                    if let Err(error) = self.cleanup_system() {
                        failures.push(error);
                        self.retry_cleanup();
                    }
                    if uuid::Uuid::parse_str(&assigned.device_id).is_ok() {
                        if let Err(error) = revoke_on_master(
                            &master_url,
                            &session.token,
                            &assigned.device_id,
                            &public_key,
                        ) {
                            failures.push(format!("主控撤销未确认：{error}"))
                        }
                    }
                    return Err(failures.join("；"));
                }
            };
            // The master accumulates a new, zero-based counter for each
            // successful registration, even on a same-account reconnect.
            // session_gate excludes all late samples from the old generation.
            self.reset_traffic();
            let device_id = assigned.device_id.clone();
            start_peer_sync(
                Arc::clone(&transport),
                self.tunnel_name.clone(),
                master_url.clone(),
                connection_auth.clone(),
                &assigned,
                public_key.clone(),
                Arc::clone(&stop),
                Arc::clone(&self.session_gate),
                Arc::clone(&self.routes),
            );
            *self.p2p.lock().expect("p2p state poisoned") = Some(transport);
            *self.node_proxy.lock().expect("node proxy state poisoned") = Some(proxy);
            *self
                .dns_forwarder
                .lock()
                .expect("DNS forwarder state poisoned") = dns_forwarder;
            *self.active_config.lock().expect("tunnel state poisoned") = Some(ActiveConfig {
                file,
                public_key: public_key.clone(),
                device_id: device_id.clone(),
                auth: connection_auth.clone(),
                master_url: master_url.clone(),
            });
            *self.heartbeat_stop.lock().expect("tunnel state poisoned") = Some(Arc::clone(&stop));
            lease.supervise(self, stop, assigned.server_public_key.clone());
            Ok(Established {
                config: assigned,
                details,
                allowed_ips,
                route_count,
                dns_servers,
            })
        }
    }

    #[cfg(windows)]
    pub(super) fn wait_for_gateway(
        &self,
        config: &DeviceConfig,
        client_public_key: &str,
        proxy: &node_proxy::NodeProxy,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        let deadline = started + std::time::Duration::from_secs(12);
        let mut last_detail = String::new();
        let mut keepalive_configured = false;
        let mut tunnel_public_key_verified = false;
        let mut underlay_refreshed = std::time::Instant::now();
        let mut last_diagnostic = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(3))
            .unwrap_or_else(std::time::Instant::now);
        while std::time::Instant::now() < deadline {
            // The tunnel service is installed asynchronously. Wait for its
            // interface before reading handshakes, and reject an old tunnel.
            if !tunnel_public_key_verified {
                match self.run_wg(&["show", &self.tunnel_name, "public-key"]) {
                    Ok(output) if output.status.success() => {
                        let observed_public_key =
                            String::from_utf8_lossy(&output.stdout).trim().to_string();
                        if observed_public_key.is_empty() || observed_public_key == "(none)" {
                            last_detail = "WireGuard 隧道接口正在初始化".into();
                            std::thread::sleep(std::time::Duration::from_millis(250));
                            continue;
                        }
                        if observed_public_key != client_public_key {
                            return Err(format!(
                                "WireGuard 隧道公钥与本次注册公钥不一致，拒绝使用旧隧道（期望 {client_public_key}，实际 {observed_public_key}）"
                            ));
                        }
                        tunnel_public_key_verified = true;
                    }
                    Ok(output) => {
                        last_detail =
                            format!("等待 WireGuard 隧道接口：{}", Self::command_detail(&output));
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        continue;
                    }
                    Err(error) => {
                        last_detail = format!("等待 WireGuard 隧道接口：{error}");
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        continue;
                    }
                }
            }
            if underlay_refreshed.elapsed() >= std::time::Duration::from_secs(2) {
                let _ = proxy.refresh_underlay();
                underlay_refreshed = std::time::Instant::now();
            }
            match self.run_wg(&["show", &self.tunnel_name, "latest-handshakes"]) {
                Ok(handshake) if handshake.status.success() => {
                    if !keepalive_configured {
                        match self.run_wg(&[
                            "set",
                            &self.tunnel_name,
                            "peer",
                            &config.server_public_key,
                            "persistent-keepalive",
                            "1",
                        ]) {
                            Ok(output) if output.status.success() => {
                                keepalive_configured = true;
                            }
                            Ok(_) | Err(_) => {}
                        }
                    }
                    let handshaken = has_peer_handshake(
                        &String::from_utf8_lossy(&handshake.stdout),
                        &config.server_public_key,
                    );
                    if last_diagnostic.elapsed() >= std::time::Duration::from_secs(3) {
                        node_proxy::proxy_log(&format!(
                            "handshake_poll tunnel={} peer={} present={} remaining_s={}",
                            self.tunnel_name,
                            config.server_public_key,
                            handshaken,
                            deadline
                                .saturating_duration_since(std::time::Instant::now())
                                .as_secs()
                        ));
                        last_diagnostic = std::time::Instant::now();
                    }
                    if handshaken {
                        let _ = self.run_wg(&[
                            "set",
                            &self.tunnel_name,
                            "peer",
                            &config.server_public_key,
                            "persistent-keepalive",
                            "25",
                        ]);
                        // The tunnel public key was generated for this connection and verified
                        // immediately after installation, so a non-zero handshake on this
                        // interface cannot be a stale peer from an earlier session. Do not
                        // compare wg.exe's Unix timestamp with the process wall clock: Windows
                        // time adjustments and service/driver startup races can make that
                        // comparison reject a real handshake. WireGuard handshake is
                        // authoritative; ICMP can be blocked independently.
                        return Ok(());
                    }
                    last_detail = "隧道已启动，等待本次客户端 peer 握手".into();
                }
                Ok(output) => {
                    last_detail = Self::command_detail(&output);
                }
                Err(error) => {
                    last_detail = error;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        diagnostics::log(
            "connection",
            &format!(
                "handshake_timeout_elapsed_ms={}",
                started.elapsed().as_millis()
            ),
        );
        Err(format!(
            "WireGuard 隧道已安装但未完成握手（{last_detail}）。请检查防火墙、所选节点的 WireGuard UDP 端口和回程路由。",
        ))
    }

    #[cfg(windows)]
    pub(super) fn uninstall_and_wait(&self) -> Result<(), String> {
        // The service can exist while its interface is temporarily absent. Always
        // request uninstall so a stopped old tunnel cannot win the next install.
        tunnel_service::remove(&self.tunnel_name)
    }

    pub(super) fn take_remote_revocation(&self) -> bool {
        self.remote_revoked.load(Ordering::Acquire)
    }

    pub(super) fn reset_traffic(&self) {
        *self.traffic.lock().expect("traffic state poisoned") = TrafficStats::default();
    }

    pub(super) fn wait_for_revocations(&self) -> Option<String> {
        let jobs = std::mem::take(&mut *self.pending_revokes.lock().expect("revoke jobs poisoned"));
        let mut errors = Vec::new();
        for job in jobs {
            match job.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => errors.push(error),
                Err(_) => errors.push("设备撤销线程异常".into()),
            }
        }
        (!errors.is_empty()).then(|| errors.join("；"))
    }
}

pub(super) fn has_peer_handshake(output: &str, expected_peer: &str) -> bool {
    output.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let Some(peer) = fields.next() else {
            return false;
        };
        let Some(timestamp) = fields.next().and_then(|value| value.parse::<u64>().ok()) else {
            return false;
        };
        peer == expected_peer && timestamp > 0
    })
}

pub(super) fn parse_wireguard_peer_traffic(
    output: &str,
    expected_peer: &str,
) -> Option<(u64, u64)> {
    // wg show <interface> transfer returns one public key, received
    // bytes and sent bytes. It never exports a private or preshared key.
    output.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        if fields.next()? != expected_peer {
            return None;
        }
        let rx = fields.next()?.parse().ok()?;
        let tx = fields.next()?.parse().ok()?;
        fields.next().is_none().then_some((rx, tx))
    })
}

pub(super) fn collect_traffic_stats(
    tunnel_name: &str,
    node_public_key: &str,
    p2p: &Arc<Mutex<Option<Arc<p2p::Transport>>>>,
) -> TrafficStats {
    let mut stats = TrafficStats::default();
    if let Some(transport) = p2p.lock().expect("p2p state poisoned").as_ref() {
        stats = *transport.traffic.lock().expect("p2p traffic poisoned");
    }
    #[cfg(windows)]
    if let Ok(output) = command_output_timeout(
        hidden_command(TunnelManager::wireguard_cli()).args(["show", tunnel_name, "transfer"]),
        std::time::Duration::from_secs(3),
    ) {
        if output.status.success() {
            if let Some((rx, tx)) = parse_wireguard_peer_traffic(
                &String::from_utf8_lossy(&output.stdout),
                node_public_key,
            ) {
                stats.node_rx_bytes = rx;
                stats.node_tx_bytes = tx;
            }
        }
    }
    stats
}

// Serialize all fixed-name tunnel mutations with connection replacement. An
// old HTTP response must recheck cancellation *after* acquiring this gate.
pub(super) fn live_session<'a>(
    gate: &'a Mutex<()>,
    stop: &AtomicBool,
) -> Option<std::sync::MutexGuard<'a, ()>> {
    let guard = gate.lock().expect("session gate poisoned");
    (!stop.load(Ordering::Acquire)).then_some(guard)
}
