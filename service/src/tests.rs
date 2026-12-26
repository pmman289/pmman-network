use super::*;

#[cfg(windows)]
#[test]
fn bounded_command_drains_output_larger_than_pipe_buffer() {
    for suffix in ["", " 1>&2"] {
        let output = command_output_timeout(
            hidden_command("cmd.exe").args([
                "/d",
                "/c",
                &format!("for /L %n in (1,1,2048) do @echo fixture-output{suffix}"),
            ]),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(output.status.success());
        assert!(output.stdout.len() + output.stderr.len() > 16 * 1024);
    }
}

#[cfg(windows)]
#[test]
fn bounded_command_kills_only_its_own_child_on_timeout() {
    let started = std::time::Instant::now();
    let error = command_output_timeout(
        hidden_command("cmd.exe").args([
            "/d",
            "/c",
            "for /L %n in (1,1,2147483647) do @echo fixture-output",
        ]),
        std::time::Duration::from_millis(80),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn control_plane_http_is_limited_to_loopback_development_addresses() {
    assert!(validate_control_plane_url("https://network.pmman.tech").is_ok());
    assert!(validate_control_plane_url("http://127.0.0.1:8080").is_ok());
    assert!(validate_control_plane_url("http://[::1]:8080").is_ok());
    assert!(validate_control_plane_url("http://network.pmman.tech").is_err());
    assert!(validate_control_plane_url("http://user:pass@127.0.0.1:8080").is_err());
}

#[test]
fn port_forward_errors_replace_stale_generic_connection_message() {
    let mut snapshot = ClientSnapshot {
        message: "已连接到内网".into(),
        port_forward_message: "端口转发已建立".into(),
        ..Default::default()
    };

    set_port_forward_error(&mut snapshot, "创建端口转发失败：HTTP 502；节点应用超时");

    assert_eq!(snapshot.message, "创建端口转发失败：HTTP 502；节点应用超时");
    assert_eq!(snapshot.port_forward_message, snapshot.message);
}

#[test]
fn firewall_failure_after_handshake_is_connected_success_with_warning() {
    let mut snapshot = ClientSnapshot {
        state: "connected".into(),
        tunnel_mode: Some("wireguard".into()),
        ipv4: Some("192.0.2.42".into()),
        message: "已连接到内网".into(),
        port_forwards: vec![PortForwardView {
            forward_id: "fixture-lease".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let result = firewall_sync_response(&mut snapshot, "connect", Err("Windows 错误 5".into()));
    assert!(
        result.ok,
        "Tauri must receive the successful connected snapshot"
    );
    assert_eq!(result.status.state, "connected");
    assert_eq!(result.status.tunnel_mode.as_deref(), Some("wireguard"));
    assert_eq!(result.status.ipv4.as_deref(), Some("192.0.2.42"));
    assert_eq!(result.status.message, "已连接到内网");
    assert_eq!(result.status.port_forwards[0].forward_id, "fixture-lease");
    assert!(result
        .status
        .port_forward_firewall_warning
        .contains("Windows 错误 5"));
}

#[test]
fn firewall_sync_does_not_turn_completed_forward_mutations_into_errors() {
    for operation in ["list", "create", "release"] {
        let mut snapshot = ClientSnapshot {
            state: "connected".into(),
            message: "已连接到内网".into(),
            port_forward_message: "操作已完成".into(),
            ..Default::default()
        };
        let response = firewall_sync_response(&mut snapshot, operation, Err("系统策略拒绝".into()));
        assert!(response.ok);
        assert_eq!(response.status.port_forward_message, "操作已完成");
        assert_eq!(response.status.message, "已连接到内网");
        assert!(!response.status.port_forward_firewall_warning.is_empty());
    }
}

#[test]
fn firewall_warning_survives_status_and_clears_only_after_successful_sync() {
    let state = ipc_test_state();
    {
        let mut snapshot = state.snapshot.lock().unwrap();
        firewall_sync_response(&mut snapshot, "connect", Err("fixture-denied".into()));
    }
    for _ in 0..2 {
        let response = handle_request(&state, IpcRequest::new(Action::Status));
        assert_eq!(response.status.state, "connected");
        assert!(!response.status.port_forward_firewall_warning.is_empty());
    }
    let mut snapshot = state.snapshot.lock().unwrap();
    let response = firewall_sync_response(&mut snapshot, "list", Ok(()));
    assert!(response.ok);
    assert!(response.status.port_forward_firewall_warning.is_empty());
    assert_eq!(response.status.state, "connected");
}

#[test]
fn port_forward_firewall_rules_are_exact_ports_and_protocols() {
    let forward = |state: &str, port: u16, protocols| PortForwardView {
        state: state.into(),
        target_port: port,
        protocols,
        ..Default::default()
    };
    let rules = port_forward_firewall_rules(&[
        forward(
            "active",
            22,
            vec![PortForwardProtocol::Tcp, PortForwardProtocol::Udp],
        ),
        forward("applying", 22, vec![PortForwardProtocol::Tcp]),
        forward("released", 3389, vec![PortForwardProtocol::Tcp]),
    ]);
    assert_eq!(rules, vec![("TCP".into(), 22), ("UDP".into(), 22)]);
}

#[test]
fn node_dns_is_first_and_local_dns_is_fallback() {
    let merged = merge_dns_servers(
        &["10.20.0.53".into(), "fd20:1000::53".into()],
        &["192.168.1.1".into(), "10.20.0.53".into(), "invalid".into()],
    );
    assert_eq!(
        merged,
        vec![
            "10.20.0.53".to_string(),
            "fd20:1000::53".to_string(),
            "192.168.1.1".to_string()
        ]
    );
}

#[test]
fn client_dns_policy_keeps_domestic_local_and_foreign_on_node() {
    let config = DeviceConfig {
        dns_servers: vec!["10.88.0.1".into()],
        dns_policy: Some(pmman_protocol::ClientDnsPolicy {
            geosite: None,
            domestic_rules: vec!["cn.example".into()],
            foreign_rules: vec!["global.example".into()],
        }),
        ..serde_json::from_value(serde_json::json!({
            "rate_limit": {"uploadMbps": 0, "downloadMbps": 0},
            "ipv4": "10.88.0.2/32",
            "ipv6": "fd88::2/128",
            "routes": [],
            "config_version": 1,
            "device_id": "device",
            "server_public_key": "key",
            "endpoint": "node:51820"
        }))
        .unwrap()
    };
    let policy = client_dns_policy(&config, &["192.168.1.1".into()], None).unwrap();
    let node: std::net::SocketAddr = "10.88.0.1:53".parse().unwrap();
    let local: std::net::SocketAddr = "192.168.1.1:53".parse().unwrap();
    assert_eq!(policy.primary, vec![node]);
    assert!(policy.fallback.is_empty());
    assert_eq!(policy.domestic_upstreams, vec![local]);
    assert!(policy.rules.contains(&("cn.example".into(), vec![local])));
    assert!(policy
        .rules
        .contains(&("global.example".into(), vec![node])));
}

#[test]
fn handshake_accepts_current_peer_without_wall_clock_comparison() {
    let peer = "BChmmv4Vny/ygqbk7ZXZ1K8gUjFKFceP6engsc2fpg0=";
    assert!(has_peer_handshake(&format!("{peer} 1"), peer));
    assert!(!has_peer_handshake(&format!("{peer} 0"), peer));
    assert!(!has_peer_handshake("other-peer 1791369520", peer));
}

#[test]
fn refreshed_authorization_updates_modes_without_resetting_connection_state() {
    let session = AuthSession {
        token: "token".into(),
        user_id: "user".into(),
        username: "alice".into(),
        role: "user".into(),
        allow_ipv4_global: false,
        allow_ipv6_global: true,
        allow_ipv4_split: false,
        allow_ipv6_split: false,
    };
    let mut snapshot = ClientSnapshot {
        state: "disconnected".into(),
        ipv4_mode: "global".into(),
        ipv6_mode: "split".into(),
        ..Default::default()
    };
    update_authenticated_snapshot(&mut snapshot, &session);
    assert!(snapshot.authenticated);
    assert!(!snapshot.allow_ipv4_global);
    assert!(snapshot.allow_ipv6_global);
    assert_eq!(snapshot.ipv4_mode, "internal");
    assert_eq!(snapshot.ipv6_mode, "internal");

    snapshot.state = "connected".into();
    snapshot.ipv4_mode = "global".into();
    update_authenticated_snapshot(&mut snapshot, &session);
    assert_eq!(snapshot.ipv4_mode, "global");
}

#[test]
fn only_master_unauthorized_responses_trigger_session_recovery() {
    assert!(is_session_expired_error("主控 HTTP 401；登录会话已失效"));
    assert!(!is_session_expired_error("主控 HTTP 503；当前没有可用节点"));
    assert!(!is_session_expired_error("节点列表获取失败：timeout"));
    assert!(is_session_expired_error(
        "日志上报失败：HTTP 401 Unauthorized；客户端会话无效"
    ));
    assert!(!is_session_expired_error(
        "主控 HTTP 503；upstream HTTP 401"
    ));
}

#[test]
fn heartbeat_session_expiry_is_not_device_revocation() {
    assert!(is_session_expired_error(
        &heartbeat_status(401).err().unwrap()
    ));
    for status in [403, 404, 409] {
        assert!(matches!(
            heartbeat_status(status),
            Ok(HeartbeatResult::Revoked)
        ));
    }
    for status in [429, 500, 502, 503] {
        assert!(heartbeat_status(status).is_err());
    }
    assert!(matches!(
        heartbeat_status(204),
        Ok(HeartbeatResult::Active(_))
    ));
}

fn ipc_test_state() -> ServiceState {
    ServiceState {
        command_gate: Arc::new(Mutex::new(())),
        auth_refresh_gate: Arc::new(Mutex::new(())),
        snapshot: Arc::new(Mutex::new(ClientSnapshot {
            state: "connected".into(),
            tunnel_mode: Some("wireguard".into()),
            ..Default::default()
        })),
        tunnel: Arc::new(TunnelManager::from_environment()),
        auth: Arc::new(Mutex::new(None)),
        auth_generation: Arc::new(AtomicU64::new(0)),
        selected_node: Arc::new(Mutex::new(None)),
    }
}

#[test]
fn status_stays_available_during_mutation_and_transport_cleanup() {
    let state = ipc_test_state();
    let command = state.command_gate.lock().unwrap();
    let proxy = state.tunnel.node_proxy.lock().unwrap();
    let p2p = state.tunnel.p2p.lock().unwrap();
    let traffic = state.tunnel.traffic.lock().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let other = state.clone();
    let worker = std::thread::spawn(move || {
        send.send(handle_request(&other, IpcRequest::new(Action::Status)))
            .unwrap();
    });
    let result = receive.recv_timeout(std::time::Duration::from_secs(1));
    drop((command, proxy, p2p, traffic));
    worker.join().unwrap();
    assert!(result.unwrap().ok);
}

#[test]
fn concurrent_mutations_reject_without_corrupting_connection_state() {
    let state = ipc_test_state();
    let _command = state.command_gate.lock().unwrap();
    let result = handle_request(&state, IpcRequest::new(Action::Disconnect));
    assert!(!result.ok);
    assert!(result.status.command_busy);
    assert_eq!(
        serde_json::to_value(&result.status).unwrap()["commandBusy"],
        true
    );
    let read = handle_request(&state, IpcRequest::new(Action::Status));
    assert!(read.ok && !read.status.command_busy);
    assert!(serde_json::to_value(&read.status)
        .unwrap()
        .get("commandBusy")
        .is_none());
    assert_eq!(result.status.state, "connected");
    assert_eq!(state.snapshot.lock().unwrap().state, "connected");
}

#[test]
fn cleanup_cancel_bypasses_command_gate_but_cannot_cancel_installed_tunnel() {
    let state = ipc_test_state();
    let _command = state.command_gate.lock().unwrap();
    assert!(!handle_request(&state, IpcRequest::new(Action::CancelConnect)).ok);
    assert!(!state.tunnel.connect_cancelled.load(Ordering::Acquire));
    {
        let mut snapshot = state.snapshot.lock().unwrap();
        snapshot.state = "connecting".into();
        snapshot.connection_waiting_cleanup = true;
        snapshot.message = connection_retry::WAIT_MESSAGE.into();
    }
    assert!(
        handle_request(&state, IpcRequest::new(Action::Status))
            .status
            .connection_waiting_cleanup
    );
    let response = handle_request(&state, IpcRequest::new(Action::CancelConnect));
    assert!(response.ok);
    assert_eq!(response.status.state, "connecting");
    assert!(state.tunnel.connect_cancelled.load(Ordering::Acquire));
    state.snapshot.lock().unwrap().connection_waiting_cleanup = false;
    assert!(!handle_request(&state, IpcRequest::new(Action::CancelConnect)).ok);
}

#[test]
fn intentional_cancellation_is_successful_ipc_not_connection_failure() {
    let mut snapshot = ClientSnapshot {
        state: "connecting".into(),
        connection_waiting_cleanup: true,
        ..Default::default()
    };
    let response = connection_error_response(&mut snapshot, connection_retry::CANCELLED.into());
    assert!(response.ok);
    assert_eq!(response.status.state, "disconnected");
    assert!(!response.status.connection_waiting_cleanup);
    let response = connection_error_response(&mut snapshot, "主控撤销未完成".into());
    assert!(!response.ok);
    assert_eq!(response.status.state, "error");
}

#[test]
fn registration_retries_real_http_cleanup_response_with_same_request() {
    use std::io::{BufRead, BufReader, Read};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for index in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            requests.push(body);
            let (status, json) = if index == 0 {
                (
                    "409 Conflict",
                    serde_json::json!({"error":"地址策略已变更，旧连接及端口映射尚未清理，请断开后稍候重试"}),
                )
            } else {
                (
                    "200 OK",
                    serde_json::json!({"device_id":"fixture-device","ipv4":"192.0.2.1","ipv6":"2001:db8::1","routes":[],"config_version":7,"server_public_key":"fixture","endpoint":"127.0.0.1:51820"}),
                )
            };
            let body = json.to_string();
            write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        assert_eq!(
            requests[0], requests[1],
            "key, node and modes must remain stable"
        );
    });
    let mut progress = 0;
    let config = connection_retry::run(
        std::time::Duration::from_secs(5),
        std::time::Duration::ZERO,
        &AtomicBool::new(false),
        |remaining| {
            control_plane_config(
                &url,
                "fixture-token",
                &RegisterRequest {
                    node_id: "fixture-node",
                    entry_id: None,
                    public_key: "fixture-key",
                    ipv4_mode: "internal",
                    ipv6_mode: "internal",
                    split_route_source: split_routes::SOURCE,
                },
                remaining,
            )
        },
        |n, _| progress = n,
    )
    .unwrap();
    assert_eq!(config.device_id, "fixture-device");
    assert_eq!(progress, 1);
    server.join().unwrap();
}

#[test]
fn revocation_remains_visible_to_all_readers_and_clears_split_details() {
    let state = ipc_test_state();
    state.tunnel.remote_revoked.store(true, Ordering::Release);
    for _ in 0..2 {
        let result = handle_request(&state, IpcRequest::new(Action::Status));
        assert_eq!(result.status.state, "disconnected");
        assert!(result.status.tunnel_mode.is_none());
        assert!(result.status.allowed_ips.is_empty());
    }
}

#[test]
fn stale_firewall_cleanup_cannot_touch_replacement_session() {
    let gate = Mutex::new(());
    let active = Mutex::new(Some(()));
    assert!(!when_session_idle(&gate, &active, || panic!(
        "new connection rules deleted"
    )));
    active.lock().unwrap().take();
    let mut cleaned = false;
    assert!(when_session_idle(&gate, &active, || {
        assert!(gate.try_lock().is_err());
        cleaned = true;
    }));
    assert!(cleaned);
}

#[test]
fn logout_waits_for_pending_remote_revoke_before_invalidating_auth() {
    let state = ipc_test_state();
    let finished = Arc::new(AtomicBool::new(false));
    let (release, wait) = std::sync::mpsc::channel();
    let job_finished = Arc::clone(&finished);
    state
        .tunnel
        .pending_revokes
        .lock()
        .unwrap()
        .push(std::thread::spawn(move || {
            wait.recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            job_finished.store(true, Ordering::Release);
            Ok(())
        }));
    release.send(()).unwrap();
    assert!(state.tunnel.wait_for_revocations().is_none());
    assert!(finished.load(Ordering::Acquire));
    assert!(state.tunnel.pending_revokes.lock().unwrap().is_empty());
    let epoch = state.auth_generation.load(Ordering::Acquire);
    assert!(state.take_auth_for_logout().is_none());
    assert_eq!(state.auth_generation.load(Ordering::Acquire), epoch + 1);
}

#[test]
fn permanent_auth_failure_is_visible_even_after_tunnel_cleanup() {
    let state = ipc_test_state();
    state.tunnel.remote_revoked.store(true, Ordering::Release);
    state.tunnel.auth_expired.store(true, Ordering::Release);
    state.snapshot.lock().unwrap().authenticated = true;
    let result = handle_request(&state, IpcRequest::new(Action::Status));
    assert!(!result.status.authenticated);
    assert_eq!(result.status.state, "disconnected");
    assert!(result.status.message.contains("重新登录"));
}

#[test]
fn late_old_session_response_cannot_mutate_replacement_tunnel() {
    let gate = Arc::new(Mutex::new(()));
    let stopped = Arc::new(AtomicBool::new(false));
    let replacement = gate.lock().unwrap();
    let (ready, response) = std::sync::mpsc::channel();
    let old_gate = Arc::clone(&gate);
    let old_stop = Arc::clone(&stopped);
    let late_response = std::thread::spawn(move || {
        // Simulate an HTTP response arriving during disconnect/reconnect.
        ready.send(()).unwrap();
        live_session(&old_gate, &old_stop).is_some()
    });
    response.recv().unwrap();
    stopped.store(true, Ordering::Release);
    drop(replacement);
    assert!(!late_response.join().unwrap());
    let new_stop = AtomicBool::new(false);
    assert!(live_session(&gate, &new_stop).is_some());
}

fn test_node(id: &str, healthy: bool, latency_ms: Option<u64>) -> NodeInfo {
    NodeInfo {
        rate_limit: NodeRateLimit::default(),
        node_id: id.into(),
        entry_id: id.into(),
        physical_node_id: id.into(),
        name: id.into(),
        wireguard_endpoint: format!("{id}:51820"),
        probe_endpoint: format!("{id}:51840"),
        probe_mode: "udp".into(),
        region: None,
        healthy,
        node_healthy: healthy,
        latency_ms,
        sort_order: 0,
    }
}

#[test]
fn probe_health_uses_control_plane_when_every_probe_is_filtered() {
    let mut nodes = vec![test_node("a", true, None), test_node("b", false, None)];
    apply_probe_health(&mut nodes, &[true, false]);
    assert_eq!(
        nodes.iter().map(|node| node.healthy).collect::<Vec<_>>(),
        [true, false]
    );
}

#[test]
fn probe_health_prefers_measured_candidates_when_any_probe_succeeds() {
    let mut nodes = vec![test_node("a", true, Some(12)), test_node("b", true, None)];
    apply_probe_health(&mut nodes, &[true, true]);
    assert_eq!(
        nodes.iter().map(|node| node.healthy).collect::<Vec<_>>(),
        [true, false]
    );
}

#[test]
fn probe_mode_normalization_never_turns_invalid_icmp_into_udp() {
    assert_eq!(normalized_probe_mode("icmp"), Some("icmp"));
    assert_eq!(normalized_probe_mode(" ICMP "), Some("icmp"));
    assert_eq!(normalized_probe_mode("udp"), Some("udp"));
    assert_eq!(normalized_probe_mode("icmpv6"), None);
    assert_eq!(normalized_probe_mode(""), None);
}

#[test]
fn windows_ping_latency_uses_reply_time_without_process_startup() {
    assert_eq!(
        parse_windows_ping_latency(b"Reply from 112.95.75.227: bytes=32 time=24ms TTL=100\r\n"),
        Some(24)
    );
    assert_eq!(
        parse_windows_ping_latency(
            "来自 112.95.75.227 的回复: 字节=32 时间=28ms TTL=100\r\n".as_bytes()
        ),
        Some(28)
    );
    assert_eq!(
        parse_windows_ping_latency(b"Reply from 127.0.0.1: time<1ms"),
        Some(1)
    );
    assert_eq!(parse_windows_ping_latency(b"Request timed out."), None);
    assert_eq!(
        parse_windows_ping_latency(&[
            0xca, 0xb1, 0xbc, 0xe4, b'=', b'2', b'7', b'm', b's', b' ', b'T', b'T', b'L', b'=',
            b'1', b'0', b'0',
        ]),
        Some(27)
    );
    let utf16 = "Reply from 112.95.75.227: bytes=32 time=26ms TTL=100"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    assert_eq!(parse_windows_ping_latency(&utf16), Some(26));
}

#[test]
fn udp_latency_accepts_challenge_echo_and_ignores_wrong_or_oversized_replies() {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let endpoint = socket.local_addr().unwrap().to_string();
    let responder = std::thread::spawn(move || {
        for _ in 0..3 {
            let mut packet = [0u8; UDP_PING_SIZE];
            let (length, source) = socket.recv_from(&mut packet).unwrap();
            assert_eq!(length, UDP_PING_SIZE);
            assert_eq!(&packet[..8], UDP_PING_MAGIC);
            let mut wrong = packet;
            wrong[8] ^= 1;
            socket.send_to(&wrong, source).unwrap();
            let mut oversized = packet.to_vec();
            oversized.push(0);
            socket.send_to(&oversized, source).unwrap();
            socket.send_to(&packet, source).unwrap();
        }
    });
    assert!(udp_latency(&endpoint).is_some());
    responder.join().unwrap();
}

#[test]
fn udp_latency_rejects_nonmatching_nonce_with_bounded_wait() {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let endpoint = socket.local_addr().unwrap().to_string();
    let responder = std::thread::spawn(move || {
        for _ in 0..3 {
            let mut packet = [0u8; UDP_PING_SIZE];
            let (_, source) = socket.recv_from(&mut packet).unwrap();
            packet[8] ^= 1;
            socket.send_to(&packet, source).unwrap();
        }
    });
    let started = std::time::Instant::now();
    assert_eq!(udp_latency(&endpoint), None);
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    responder.join().unwrap();
}
#[test]
fn stale_restore_cannot_reauthenticate_after_logout_or_replace_a_login() {
    let state = ServiceState {
        command_gate: Arc::new(Mutex::new(())),
        auth_refresh_gate: Arc::new(Mutex::new(())),
        snapshot: Arc::new(Mutex::new(ClientSnapshot {
            auth_restore_pending: true,
            ..Default::default()
        })),
        tunnel: Arc::new(TunnelManager::from_environment()),
        auth: Arc::new(Mutex::new(None)),
        auth_generation: Arc::new(AtomicU64::new(1)),
        selected_node: Arc::new(Mutex::new(None)),
    };
    let session = AuthSession {
        token: "test-token".into(),
        user_id: "test-id".into(),
        username: "test-user".into(),
        role: "user".into(),
        allow_ipv4_global: false,
        allow_ipv6_global: false,
        allow_ipv4_split: false,
        allow_ipv6_split: false,
    };
    assert!(!commit_restored_login(&state, &session, Vec::new(), 0));
    assert!(state.auth.lock().unwrap().is_none());
    assert!(!state.snapshot.lock().unwrap().authenticated);
    assert!(commit_restored_login(&state, &session, Vec::new(), 1));
    assert!(!state.snapshot.lock().unwrap().auth_restore_pending);
    let mut late = session.clone();
    late.username = "late-user".into();
    assert!(!commit_restored_login(&state, &late, Vec::new(), 1));
    assert_eq!(
        state.auth.lock().unwrap().as_ref().unwrap().username,
        "test-user"
    );
    assert_eq!(
        state.snapshot.lock().unwrap().username.as_deref(),
        Some("test-user")
    );
}

#[test]
fn service_starts_disconnected() {
    let state = ServiceState {
        command_gate: Arc::new(Mutex::new(())),
        auth_refresh_gate: Arc::new(Mutex::new(())),
        snapshot: Arc::new(Mutex::new(ClientSnapshot {
            state: "disconnected".into(),
            message: String::new(),
            node_selection: "auto".into(),
            ipv4_mode: "internal".into(),
            ipv6_mode: "internal".into(),
            ..Default::default()
        })),
        tunnel: Arc::new(TunnelManager::from_environment()),
        auth: Arc::new(Mutex::new(None)),
        auth_generation: Arc::new(AtomicU64::new(0)),
        selected_node: Arc::new(Mutex::new(None)),
    };
    let response = handle_request(&state, IpcRequest::new(Action::Status));
    assert!(response.ok);
    assert_eq!(response.status.state, "disconnected");
}

#[test]
fn built_in_split_routes_are_composed_by_family_and_mode() {
    let config = DeviceConfig {
        rate_limit: NodeRateLimit::default(),
        ipv4: "10.88.0.10/32".into(),
        ipv6: "fd88:1000::a/128".into(),
        routes: vec!["10.20.0.0/16".into(), "fd20:1000::/48".into()],
        ipv4_mode: "split".into(),
        ipv6_mode: "internal".into(),
        dns_servers: Vec::new(),
        dns_policy: None,
        config_version: 1,
        device_id: "device".into(),
        server_public_key: "server".into(),
        endpoint: "node:51820".into(),
        entry_id: None,
        physical_node_id: None,
        gateway_ipv4: None,
        gateway_ipv6: None,
        split_route_source: Some(split_routes::SOURCE.into()),
    };
    let composed = compose_routes(&config).unwrap();
    assert!(composed.routes.contains(&"10.20.0.0/16".into()));
    assert!(composed.routes.contains(&"1.0.0.0/24".into()));
    assert!(!composed.routes.iter().any(|route| route == "2000::/16"));
    assert!(composed.metadata.unwrap().ipv6_count > 1000);

    let mut legacy = config.clone();
    legacy.split_route_source = None;
    legacy.ipv6_mode = "internal".into();
    legacy
        .routes
        .extend(["::/0".into(), "::/1".into(), "8000::/1".into()]);
    let legacy_routes = compose_routes(&legacy).unwrap().routes;
    assert!(!legacy_routes
        .iter()
        .any(|route| { matches!(route.as_str(), "::/0" | "::/1" | "8000::/1") }));
    assert!(wireguard_allowed_ips(&legacy, &legacy_routes).contains(&"::/0".into()));

    let mut global = config;
    global.ipv4_mode = "global".into();
    let global_composed = compose_routes(&global).unwrap();
    assert!(global_composed.metadata.is_none());
    let global_routes = global_composed.routes;
    assert!(global_routes.contains(&"0.0.0.0/1".into()));
    assert!(global_routes.contains(&"128.0.0.0/1".into()));
}

#[test]
fn tunnel_mtu_subtracts_family_specific_wireguard_overhead() {
    assert_eq!(tunnel_mtu_from_path(1500, false).unwrap(), 1420);
    assert_eq!(tunnel_mtu_from_path(1500, true).unwrap(), 1420);
    assert_eq!(tunnel_mtu_from_path(1400, false).unwrap(), 1340);
    assert_eq!(tunnel_mtu_from_path(1400, true).unwrap(), 1320);
}

#[test]
fn tunnel_mtu_rejects_a_path_that_cannot_carry_ipv6() {
    assert!(tunnel_mtu_from_path(1339, false).is_err());
    assert!(tunnel_mtu_from_path(1359, true).is_err());
}

#[test]
fn p2p_directory_errors_explain_empty_and_json_http_failures() {
    let error = parse_peer_directory_response(503, "").unwrap_err();
    assert_eq!(error, "主控 HTTP 503；当前没有健康节点");

    let error = parse_peer_directory_response(502, r#"{"error":"节点心跳暂不可用"}"#).unwrap_err();
    assert_eq!(error, "主控 HTTP 502；节点心跳暂不可用");
}

#[test]
fn restored_account_never_inherits_previous_reports_policies_or_bytes() {
    let state = ipc_test_state();
    {
        let mut previous = state.snapshot.lock().unwrap();
        previous.authenticated = true;
        previous.user_id = Some("previous".into());
        previous.diagnostic_upload_id = Some("previous-report".into());
        previous.diagnostic_upload_message = "previous".into();
        previous.port_forward_quota.limit = 17;
        previous.port_forward_entries.push(PortForwardEntryView {
            entry_id: "previous".into(),
            ..Default::default()
        });
        previous.port_forwards.push(PortForwardView {
            user_id: "previous".into(),
            ..Default::default()
        });
        previous.port_forward_message = "previous".into();
        previous.port_forward_firewall_warning = "previous".into();
        previous.node_dns_servers = vec!["192.0.2.11".into()];
        previous.traffic_stats.node_rx_bytes = 33;
    }
    *state.tunnel.traffic.lock().unwrap() = TrafficStats {
        node_rx_bytes: 77,
        ..Default::default()
    };
    let replacement = AuthSession {
        token: String::new(),
        user_id: "next".into(),
        username: "new".into(),
        role: "user".into(),
        allow_ipv4_global: false,
        allow_ipv6_global: false,
        allow_ipv4_split: false,
        allow_ipv6_split: false,
    };
    assert!(commit_restored_login(&state, &replacement, Vec::new(), 0));
    let current = handle_request(&state, IpcRequest::new(Action::Status)).status;
    assert!(current.authenticated);
    assert_eq!(current.user_id.as_deref(), Some("next"));
    assert!(current.port_forward_entries.is_empty() && current.port_forwards.is_empty());
    assert_eq!(current.port_forward_quota.limit, 0);
    assert!(
        current.port_forward_message.is_empty() && current.port_forward_firewall_warning.is_empty()
    );
    assert!(current.diagnostic_upload_message.is_empty() && current.diagnostic_upload_id.is_none());
    assert_eq!(current.traffic_stats, TrafficStats::default());
    assert!(current.node_dns_servers.is_empty());
    assert!(!serde_json::to_string(&current)
        .unwrap()
        .contains("previous"));
}

#[test]
fn expired_session_does_not_serve_previous_identity_to_a_second_reader() {
    let state = ipc_test_state();
    {
        let mut snapshot = state.snapshot.lock().unwrap();
        snapshot.authenticated = true;
        snapshot.username = Some("old-user".into());
        snapshot.diagnostic_upload_id = Some("old-report".into());
        snapshot.port_forward_quota.limit = 22;
    }
    state.tunnel.auth_expired.store(true, Ordering::Release);
    for _ in 0..2 {
        let status = handle_request(&state, IpcRequest::new(Action::Status)).status;
        assert!(!status.authenticated);
        assert!(status.username.is_none() && status.diagnostic_upload_id.is_none());
        assert_eq!(status.port_forward_quota.limit, 0);
    }
}

#[test]
fn a_probe_cannot_reauthorize_offline_entries_or_invent_candidates() {
    assert!(probe_candidates(Vec::new()).is_empty());
    let mut nodes = vec![
        test_node("disabled", false, Some(1)),
        test_node("healthy", true, None),
    ];
    apply_probe_health(&mut nodes, &[false, true]);
    assert!(!nodes[0].healthy);
    assert!(nodes[1].healthy && nodes[1].latency_ms.is_none());
}

#[test]
fn probe_has_no_authenticated_identity_and_accepts_only_status() {
    for action in [
        Action::Login,
        Action::Logout,
        Action::Connect,
        Action::PrepareExit,
    ] {
        let denied = lifecycle::probe_response(IpcRequest::new(action));
        assert!(!denied.ok && !denied.status.authenticated && !denied.status.auth_restore_pending);
    }
    let ok = lifecycle::probe_response(IpcRequest::new(Action::Status));
    assert!(ok.ok);
    assert_eq!(
        ok.status.client_update.current_version,
        CLIENT_DISPLAY_VERSION
    );
    assert!(ok.status.user_id.is_none() && ok.status.tunnel_mode.is_none());
}

#[test]
fn startup_recovers_orphan_before_authentication_and_offers_retry_on_failure() {
    let state = ipc_test_state();
    let cleaned = AtomicBool::new(false);
    let restored = AtomicBool::new(false);
    assert!(!lifecycle::recover(
        &state,
        || Err("SCM busy".into()),
        || panic!("login before cleanup")
    ));
    let status = handle_request(&state, IpcRequest::new(Action::Status)).status;
    assert!(status.cleanup_pending && !status.auth_restore_pending && status.tunnel_mode.is_none());
    assert!(lifecycle::recover(
        &state,
        || {
            state.tunnel.cleanup_pending.store(false, Ordering::Release);
            cleaned.store(true, Ordering::Release);
            Ok(())
        },
        || {
            assert!(cleaned.load(Ordering::Acquire));
            restored.store(true, Ordering::Release);
        }
    ));
    assert!(restored.load(Ordering::Acquire));
    let status = handle_request(&state, IpcRequest::new(Action::Status)).status;
    assert!(!status.cleanup_pending);
    assert_eq!(status.state, "disconnected");
}

#[test]
fn a_firewall_warning_cannot_keep_an_already_removed_tunnel_connected_on_exit() {
    let state = ipc_test_state();
    let snapshot = state.snapshot.lock().unwrap().clone();
    let failed = lifecycle::exit_response(snapshot.clone(), Err("SCM pending".into()));
    assert!(!failed.ok);
    let warning = lifecycle::exit_response(
        snapshot,
        Ok(lifecycle::ExitCleanup {
            remote: None,
            firewall: Err("NetSecurity unavailable".into()),
        }),
    );
    assert!(warning.ok && warning.status.tunnel_mode.is_none());
    assert_eq!(warning.status.state, "disconnected");
    assert!(warning
        .status
        .port_forward_firewall_warning
        .contains("NetSecurity"));
    let retry = lifecycle::exit_response(
        warning.status,
        Ok(lifecycle::ExitCleanup {
            remote: None,
            firewall: Ok(()),
        }),
    );
    assert!(retry.ok && retry.status.port_forward_firewall_warning.is_empty());
}

#[test]
fn refused_parallel_exit_cannot_commit_a_disconnected_snapshot() {
    let state = ipc_test_state();
    let _mutation = state.command_gate.lock().unwrap();
    let result = handle_request(&state, IpcRequest::new(Action::PrepareExit));
    assert!(!result.ok);
    assert_eq!(result.status.tunnel_mode.as_deref(), Some("wireguard"));
}

#[test]
fn assignment_must_match_entry_family_and_authorized_modes() {
    use base64::Engine;
    let node = test_node("qa", true, None);
    let mut config = DeviceConfig {
        rate_limit: NodeRateLimit::default(),
        ipv4: "10.0.0.2/32".into(),
        ipv6: "fd80::a/128".into(),
        routes: vec![],
        ipv4_mode: "internal".into(),
        ipv6_mode: "internal".into(),
        dns_servers: vec![],
        dns_policy: None,
        config_version: 1,
        device_id: uuid::Uuid::new_v4().to_string(),
        server_public_key: base64::engine::general_purpose::STANDARD.encode([1_u8; 32]),
        endpoint: "[2001:db8::1]:51820".into(),
        entry_id: None,
        physical_node_id: None,
        gateway_ipv4: None,
        gateway_ipv6: None,
        split_route_source: None,
    };
    let valid = |c: &DeviceConfig| {
        tunnel_setup::validate_assignment(c, &node, ("internal", "internal")).is_ok()
    };
    assert!(valid(&config));
    config.entry_id = Some("other".into());
    assert!(!valid(&config));
    config.entry_id = Some("qa".into());
    config.physical_node_id = Some("other".into());
    assert!(!valid(&config));
    config.physical_node_id = None;
    config.ipv4_mode = "global".into();
    assert!(!valid(&config));
    config.ipv4_mode = "internal".into();
    config.ipv6 = "::/0".into();
    assert!(!valid(&config));
    config.ipv6 = "fd80::a/128\n[Peer]".into();
    assert!(!valid(&config));
}

#[test]
fn command_output_rejects_oversized_stdin_before_spawning() {
    let mut cmd = Command::new("must-not-execute");
    let error = command_output_with_input(
        &mut cmd,
        std::time::Duration::from_millis(10),
        Some(&[0; 257]),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn a_new_tunnel_does_not_replay_previous_traffic_for_the_same_user() {
    let state = ipc_test_state();
    let manager = &state.tunnel;
    let old = TrafficStats {
        node_rx_bytes: 1 << 30,
        p2p_relay_tx_bytes: 1024,
        ..Default::default()
    };
    *manager.traffic.lock().unwrap() = old;
    let old_stop = AtomicBool::new(true);
    let mut total = old;
    let fresh = TrafficStats {
        node_rx_bytes: 48,
        p2p_relay_tx_bytes: 19,
        ..Default::default()
    };
    {
        let _gate = manager.session_gate.lock().unwrap();
        manager.reset_traffic();
    }
    assert!(live_session(&manager.session_gate, &old_stop).is_none());
    let mut sample = manager.traffic.lock().unwrap();
    sample.retain_max(fresh);
    sample.retain_max(TrafficStats::default());
    assert_eq!(*sample, fresh);
    total.accumulate(sample.delta_since(TrafficStats::default()));
    assert_eq!(total.node_rx_bytes, old.node_rx_bytes + 48);
    assert_eq!(total.p2p_relay_tx_bytes, old.p2p_relay_tx_bytes + 19);
}

#[test]
fn traffic_is_read_by_exact_peer_in_rx_tx_order_without_key_material() {
    let transfer = "first\t123\t8\nother\t51001\t9\n";
    assert_eq!(
        parse_wireguard_peer_traffic(transfer, "other"),
        Some((51001, 9))
    );
    assert_eq!(
        parse_wireguard_peer_traffic(transfer, "first"),
        Some((123, 8))
    );
    assert_eq!(parse_wireguard_peer_traffic(transfer, "oth"), None);
    assert_eq!(
        parse_wireguard_peer_traffic("first\t99\t60\toff", "first"),
        None
    );
}

#[test]
fn cleanup_failure_is_visible_until_recovery_and_rejects_replacement() {
    let state = ipc_test_state();
    state.tunnel.remote_revoked.store(true, Ordering::Release);
    state.tunnel.cleanup_pending.store(true, Ordering::Release);
    let failed = handle_request(&state, IpcRequest::new(Action::Status)).status;
    assert!(failed.cleanup_pending && failed.state == "error");
    assert!(!handle_request(&state, IpcRequest::new(Action::Connect)).ok);
    *state.snapshot.lock().unwrap() = failed;
    state.tunnel.cleanup_pending.store(false, Ordering::Release);
    let recovered = handle_request(&state, IpcRequest::new(Action::Status)).status;
    assert_eq!(recovered.state, "disconnected");
    assert!(!recovered.cleanup_pending);
}

#[test]
fn connection_warning_survives_a_followup_status_and_is_cleared_for_a_different_account() {
    let state = ipc_test_state();
    state.tunnel.remote_revoked.store(true, Ordering::Release);
    state
        .tunnel
        .authorization_lost
        .store(true, Ordering::Release);
    let mut response = handle_request(&state, IpcRequest::new(Action::Status)).status;
    assert!(response
        .connection_warning
        .as_deref()
        .is_some_and(|text| text.contains("授权已过期")));
    response.message = "节点列表已刷新".into();
    refresh_live_status(&state, &mut response);
    assert!(response.connection_warning.is_some());
    reset_account(&mut response);
    assert!(response.connection_warning.is_none());
}

#[test]
fn directory_permissions_are_bound_to_the_current_session_and_invalidate_old_modes() {
    use pmman_protocol::control::TrafficGrants;
    let state = ipc_test_state();
    let session = AuthSession {
        token: "current".into(),
        user_id: "same".into(),
        username: "member".into(),
        role: "user".into(),
        allow_ipv4_global: true,
        allow_ipv6_global: false,
        allow_ipv4_split: false,
        allow_ipv6_split: false,
    };
    *state.auth.lock().unwrap() = Some(session.clone());
    let mut old = session.clone();
    old.token = "superseded".into();
    let updated = install_directory_grants(
        &state,
        &session,
        Some(TrafficGrants {
            ipv6_split: true,
            ..Default::default()
        }),
    )
    .unwrap();
    let mut snapshot = ClientSnapshot {
        state: "disconnected".into(),
        ipv4_mode: "global".into(),
        ..Default::default()
    };
    update_authenticated_snapshot(&mut snapshot, &updated);
    assert!(!snapshot.allow_ipv4_global && snapshot.allow_ipv6_split);
    assert_eq!(snapshot.ipv4_mode, "internal");
    assert!(
        install_directory_grants(&state, &old, Some(TrafficGrants::default()))
            .unwrap()
            .allow_ipv6_split
    );
    assert!(
        install_directory_grants(&state, &session, None)
            .unwrap()
            .allow_ipv6_split
    );
    state.auth.lock().unwrap().take();
    assert!(install_directory_grants(&state, &session, None).is_err());
}

#[test]
fn transfer_release_never_keeps_the_firewall_open_for_releasing_or_historical_rows() {
    let mut rows = Vec::new();
    for status in ["released", "releasing", "expired", "error"] {
        rows.push(PortForwardView {
            target_port: 443,
            protocols: vec![PortForwardProtocol::Tcp],
            state: status.into(),
            ..Default::default()
        });
    }
    assert!(port_forward_firewall_rules(&rows).is_empty());
}
