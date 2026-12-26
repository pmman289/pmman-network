use super::*;
#[test]
fn active_links_survive_and_idle_links_expire() {
    let peer = Peer {
        device_id: Uuid::new_v4(),
        username: "a".into(),
        public_key: "key".into(),
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88::10".into(),
        enabled: true,
        candidates: vec![],
        secret: "secret".into(),
    };
    let mut link = Link::new(peer, UdpSocket::bind("127.0.0.1:0").unwrap());
    assert!(link.activity.is_none());
    link.touch();
    link.direct = Some(("192.0.2.1:4000".parse().unwrap(), Instant::now()));
    link.expire(true);
    assert!(link.direct.is_some());
    link.expire(false);
    assert!(link.direct.is_none());
    assert_eq!(link.status.fallback_count, 1);
    assert!(link.activity.is_some());
    link.activity = Some(Instant::now() - IDLE);
    link.expire(true);
    assert!(link.activity.is_none());
    assert_eq!(link.status.path, "idle");
}
#[test]
fn maintenance_packets_do_not_extend_business_idle_and_rtt_controls_repair() {
    let peer = Peer {
        device_id: Uuid::new_v4(),
        username: "a".into(),
        public_key: "key".into(),
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88::10".into(),
        enabled: true,
        candidates: vec![],
        secret: "secret".into(),
    };
    let mut link = Link::new(peer, UdpSocket::bind("127.0.0.1:0").unwrap());
    let old = Instant::now() - IDLE;
    link.activity = Some(old);
    let mut keepalive = [0; 32];
    keepalive[0] = 4;
    link.traffic(&keepalive);
    link.traffic(&[1; 148]);
    assert_eq!(link.activity, Some(old));
    link.expire(true);
    assert!(link.activity.is_none());
    let mut data = [0; 64];
    data[0] = 4;
    link.traffic(&data);
    assert!(link.activity.is_some());
    link.status.latency_ms = Some(300);
    assert!(link.repair_delay() >= Duration::from_millis(940));
    assert!(link.direct_lease() >= Duration::from_secs(2));
    link.status.latency_ms = Some(u64::MAX);
    assert_eq!(link.repair_delay(), Duration::from_secs(1));
}
#[test]
fn direct_path_has_loss_hysteresis() {
    let peer = Peer {
        device_id: Uuid::new_v4(),
        username: "loss-test".into(),
        public_key: "key".into(),
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88::10".into(),
        enabled: true,
        candidates: vec![],
        secret: "secret".into(),
    };
    let mut link = Link::new(peer, UdpSocket::bind("127.0.0.1:0").unwrap());
    link.direct = Some(("198.51.100.10:4000".parse().unwrap(), Instant::now()));
    link.direct_timeout();
    link.direct_timeout();
    assert!(link.direct.is_some());
    assert_eq!(link.status.fallback_count, 0);
    link.direct_timeout();
    assert!(link.direct.is_none());
    assert_eq!(link.status.fallback_count, 1);
}
#[test]
fn udp_probe_candidate_is_not_reported_as_direct_before_data_ack() {
    let peer = Peer {
        device_id: Uuid::new_v4(),
        username: "probe-only".into(),
        public_key: "key".into(),
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88::10".into(),
        enabled: true,
        candidates: vec![],
        secret: "secret".into(),
    };
    let mut link = Link::new(peer, UdpSocket::bind("127.0.0.1:0").unwrap());
    link.touch();
    link.direct = Some(("198.51.100.10:4000".parse().unwrap(), Instant::now()));
    assert_eq!(link.display_path(true), "probing");
    link.confirm_direct("198.51.100.10:4000".parse().unwrap());
    assert_eq!(link.display_path(true), "direct");
}

#[test]
fn authenticated_direct_packet_adopts_endpoint_before_local_probe() {
    let peer = Peer {
        device_id: Uuid::new_v4(),
        username: "remote-first".into(),
        public_key: "key".into(),
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88::10".into(),
        enabled: true,
        candidates: vec![],
        secret: "secret".into(),
    };
    let mut link = Link::new(peer, UdpSocket::bind("127.0.0.1:0").unwrap());
    link.touch();
    let endpoint = "198.51.100.11:4001".parse().unwrap();
    assert!(link.direct.is_none());
    link.confirm_direct(endpoint);
    assert_eq!(link.direct, Some((endpoint, link.direct.unwrap().1)));
    assert_eq!(link.display_path(true), "direct");
}

#[test]
fn three_relay_repairs_block_a_flapping_direct_candidate() {
    let peer = Peer {
        device_id: Uuid::new_v4(),
        username: "relay-repair".into(),
        public_key: "key".into(),
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88::10".into(),
        enabled: true,
        candidates: vec![],
        secret: "secret".into(),
    };
    let mut link = Link::new(peer, UdpSocket::bind("127.0.0.1:0").unwrap());
    link.touch();
    link.direct = Some(("198.51.100.10:4000".parse().unwrap(), Instant::now()));
    link.direct_confirmed = true;
    link.direct_timeout();
    link.direct_timeout();
    assert!(link.direct.is_some());
    link.direct_timeout();
    assert!(link.direct.is_none());
    assert!(link.direct_blocked_until.is_some());
    assert_eq!(link.display_path(true), "probing");
}

#[test]
fn actual_datagrams_start_on_demand_switch_direct_and_fall_back_without_reinstall() {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let wg_a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let wg_b = UdpSocket::bind("127.0.0.1:0").unwrap();
    wg_a.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    wg_b.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let ua = UdpSocket::bind("127.0.0.1:0").unwrap();
    let ub = UdpSocket::bind("127.0.0.1:0").unwrap();
    ua.set_nonblocking(true).unwrap();
    ub.set_nonblocking(true).unwrap();
    let ea = ua.local_addr().unwrap();
    let eb = ub.local_addr().unwrap();
    let ba = UdpSocket::bind("127.0.0.1:0").unwrap();
    let bb = UdpSocket::bind("127.0.0.1:0").unwrap();
    ba.set_nonblocking(true).unwrap();
    bb.set_nonblocking(true).unwrap();
    let bridge_a = ba.local_addr().unwrap();
    let pa = Peer {
        device_id: a,
        username: "a".into(),
        public_key: "ka".into(),
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88::10".into(),
        enabled: true,
        candidates: vec![ea],
        secret: "pair".into(),
    };
    let pb = Peer {
        device_id: b,
        username: "b".into(),
        public_key: "kb".into(),
        ipv4: "10.88.0.11".into(),
        ipv6: "fd88::11".into(),
        enabled: true,
        candidates: vec![eb],
        secret: "pair".into(),
    };
    let relay_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    relay_socket.set_nonblocking(true).unwrap();
    let relay_ep = relay_socket.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let enabled_a = Arc::new(AtomicBool::new(true));
    let enabled_b = Arc::new(AtomicBool::new(true));
    let sa = Arc::new(Mutex::new(vec![]));
    let sb = Arc::new(Mutex::new(vec![]));
    let (ta, ra) = mpsc::channel();
    let (tb, rb) = mpsc::channel();
    ta.send(Update {
        lease: Some((
            Directory {
                node_id: "gateway".into(),
                rate_limit: NodeRateLimit {
                    upload_mbps: 1,
                    download_mbps: 1,
                },
                relay_node_id: "gateway".into(),
                relay_rate_limit: NodeRateLimit {
                    upload_mbps: 1,
                    download_mbps: 1,
                },
                device_id: a,
                relay_endpoint: relay_ep,
                relay_token: "a".into(),
                peers: vec![pb.clone()],
                refresh_ms: 1000,
            },
            Instant::now() + Duration::from_secs(30),
        )),
        bridges: HashMap::from([(pb.device_id, Arc::new(ba))]),
    })
    .unwrap();
    tb.send(Update {
        lease: Some((
            Directory {
                node_id: "gateway".into(),
                rate_limit: NodeRateLimit {
                    upload_mbps: 1,
                    download_mbps: 1,
                },
                relay_node_id: "gateway".into(),
                relay_rate_limit: NodeRateLimit {
                    upload_mbps: 1,
                    download_mbps: 1,
                },
                device_id: b,
                relay_endpoint: relay_ep,
                relay_token: "b".into(),
                peers: vec![pa.clone()],
                refresh_ms: 1000,
            },
            Instant::now() + Duration::from_secs(30),
        )),
        bridges: HashMap::from([(pa.device_id, Arc::new(bb))]),
    })
    .unwrap();
    let mut registry = RelayRegistry::default();
    registry.update(vec![
        RelayPeer {
            device_id: a,
            token: "a".into(),
        },
        RelayPeer {
            device_id: b,
            token: "b".into(),
        },
    ]);
    let sr = Arc::clone(&stop);
    let drop_relay_data = Arc::new(AtomicBool::new(true));
    let drop_data = Arc::clone(&drop_relay_data);
    let relay_worker = std::thread::spawn(move || {
        let mut buf = [0u8; MAX_DATAGRAM + 1];
        while !sr.load(Ordering::Relaxed) {
            if let Ok((n, source)) = relay_socket.recv_from(&mut buf) {
                if let Some((data, dest)) = registry.handle(&buf[..n], source) {
                    if drop_data.load(Ordering::Relaxed)
                        && Packet::parse(&data).is_some_and(|p| p.kind == DATA)
                    {
                        continue;
                    }
                    relay_socket.send_to(&data, dest).unwrap();
                }
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    });
    let s = Arc::clone(&stop);
    let e = Arc::clone(&enabled_a);
    let statuses = Arc::clone(&sa);
    let limited_a = RateLimiter::new(NodeRateLimit {
        upload_mbps: 1,
        download_mbps: 1,
    });
    let limited_a_for_worker = Arc::clone(&limited_a);
    let port = wg_a.local_addr().unwrap().port();
    let wa = std::thread::spawn(move || {
        run(
            ua,
            None,
            port,
            s,
            e,
            ra,
            statuses,
            Arc::new(Mutex::new(Candidates::default())),
            limited_a_for_worker,
            Arc::new(Mutex::new(pmman_protocol::TrafficStats::default())),
        )
    });
    let s = Arc::clone(&stop);
    let e = Arc::clone(&enabled_b);
    let statuses = Arc::clone(&sb);
    let limited_b = RateLimiter::new(NodeRateLimit {
        upload_mbps: 1,
        download_mbps: 1,
    });
    let limited_b_for_worker = Arc::clone(&limited_b);
    let port = wg_b.local_addr().unwrap().port();
    let wb = std::thread::spawn(move || {
        run(
            ub,
            None,
            port,
            s,
            e,
            rb,
            statuses,
            Arc::new(Mutex::new(Candidates::default())),
            limited_b_for_worker,
            Arc::new(Mutex::new(pmman_protocol::TrafficStats::default())),
        )
    });
    let outcome = std::panic::catch_unwind(|| {
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(sa.lock().unwrap()[0].path, "idle");
        let mut buf = [0u8; 128];
        let first_sent = Instant::now();
        wg_a.send_to(b"first encrypted WG datagram", bridge_a)
            .unwrap();
        let (n, _) = wg_b.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"first encrypted WG datagram");
        assert!(first_sent.elapsed() < Duration::from_secs(2));
        drop_relay_data.store(false, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(2);
        while sa.lock().unwrap()[0].path != "direct" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(sa.lock().unwrap()[0].path, "direct");
        // Exhaust the node relay budget. The following direct packet must
        // still arrive immediately because the direct branch never calls
        // the node limiter.
        assert!(limited_a.try_take(crate::limiter::Direction::Upload, 12_500));
        assert!(!limited_a.try_take(crate::limiter::Direction::Upload, 12_500));
        let direct_sent = Instant::now();
        wg_a.send_to(b"direct encrypted WG datagram", bridge_a)
            .unwrap();
        let (n, _) = wg_b.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"direct encrypted WG datagram");
        assert!(direct_sent.elapsed() < Duration::from_millis(500));
        enabled_a.store(false, Ordering::Release);
        std::thread::sleep(Duration::from_millis(20));
        wg_a.send_to(b"relay after toggle", bridge_a).unwrap();
        let (n, _) = wg_b.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"relay after toggle");
        std::thread::sleep(Duration::from_millis(250));
        let status = sa.lock().unwrap()[0].clone();
        assert_eq!(status.path, "relay");
        assert!(status.direct_tx_bytes > 0);
        assert!(status.relay_tx_bytes > 0);
    });
    stop.store(true, Ordering::Release);
    wa.join().unwrap();
    wb.join().unwrap();
    relay_worker.join().unwrap();
    outcome.unwrap();
}

fn test_peer() -> Peer {
    Peer {
        device_id: Uuid::new_v4(),
        username: "peer".into(),
        public_key: "test-key".into(),
        ipv4: "10.88.0.3".into(),
        ipv6: "fd88::3".into(),
        enabled: true,
        candidates: vec![],
        secret: "pair".into(),
    }
}

fn pending(sequence: u64, direct: Option<SocketAddr>, relayed: bool) -> Pending {
    Pending {
        sequence,
        packet: vec![],
        sent: Instant::now(),
        direct,
        relayed,
        attempts: 0,
    }
}

#[test]
fn ack_must_match_a_pending_send_and_the_attempted_path() {
    let selected = "192.0.2.10:9000".parse().unwrap();
    let other = "192.0.2.10:9001".parse().unwrap();
    let relay = "192.0.2.20:9000".parse().unwrap();
    let mut link = Link::new(test_peer(), UdpSocket::bind("127.0.0.1:0").unwrap());
    link.touch();
    link.direct = Some((selected, Instant::now()));
    link.pending.push_back(pending(17, Some(selected), false));
    link.pending.push_back(pending(18, None, true));
    for (seq, source) in [(19, selected), (17, other), (17, relay), (18, selected)] {
        link.acknowledge(seq, source, relay, true);
    }
    link.acknowledge(17, selected, relay, false);
    link.peer.enabled = false;
    link.acknowledge(17, selected, relay, true);
    assert!(!link.direct_confirmed);
    assert_eq!(link.pending.len(), 2);
    link.peer.enabled = true;
    link.acknowledge(17, selected, relay, true);
    assert_eq!(link.pending.len(), 1);
    assert_eq!(link.display_path(true), "direct");
    assert_eq!(link.display_path(false), "relay");
    link.expire(false);
    link.acknowledge(17, selected, relay, true);
    assert!(link.direct.is_none());
    link.acknowledge(18, relay, relay, false);
    assert!(link.pending.is_empty());
}

#[test]
fn toggle_invalidates_pending_direct_proof_without_discarding_repair_copies() {
    let selected = "192.0.2.10:9000".parse().unwrap();
    let relay = "192.0.2.20:9000".parse().unwrap();
    let mut link = Link::new(test_peer(), UdpSocket::bind("127.0.0.1:0").unwrap());
    link.touch();
    link.confirm_direct(selected);
    link.probes.push_back((unix_ms(), selected, Instant::now()));
    link.pending.push_back(pending(5, Some(selected), true));
    link.peer.enabled = false;
    link.expire(true);
    assert!(link.probes.is_empty() && link.direct.is_none());
    assert!(link.pending[0].direct.is_none());
    link.peer.enabled = true;
    link.direct = Some((selected, Instant::now()));
    link.acknowledge(5, selected, relay, true);
    assert!(!link.direct_confirmed);
    assert_eq!(link.pending.len(), 1);
    link.acknowledge(5, relay, relay, true);
    assert!(link.pending.is_empty());
    assert!(!link.direct_confirmed);
}

#[test]
fn interleaved_dual_stack_probes_do_not_cancel_or_confirm_each_other() {
    let v4 = "192.0.2.10:9000".parse().unwrap();
    let v6 = "[2001:db8::10]:9000".parse().unwrap();
    let mut link = Link::new(test_peer(), UdpSocket::bind("127.0.0.1:0").unwrap());
    link.peer.candidates.extend([v4, v6]);
    link.touch();
    let seq = unix_ms();
    for i in 0..=2 {
        for ep in [v4, v6] {
            link.probes.push_back((seq + i, ep, Instant::now()));
        }
    }
    assert!(!link.accept_probe_reply(seq, v4));
    assert!(!link.accept_probe_reply(seq, v4));
    assert!(!link.accept_probe_reply(seq, v6));
    assert!(link.accept_probe_reply(seq + 1, v4));
    assert_eq!(link.display_path(true), "probing");
    assert!(!link.accept_probe_reply(seq + 1, v6));
    assert_eq!(link.direct.unwrap().0, v4);
    link.direct_timeout();
    link.direct_timeout();
    assert!(!link.accept_probe_reply(seq + 2, v4));
    link.direct_timeout();
    assert!(link.direct.is_none());
    assert!(!link.can_direct(true));
}

#[test]
fn disabled_side_rejects_direct_frames_but_accepts_the_same_frame_over_relay() {
    for local_enabled in [true, false] {
        let local = UdpSocket::bind("127.0.0.1:0").unwrap();
        let endpoint = local.local_addr().unwrap();
        local.set_nonblocking(true).unwrap();
        let relay = UdpSocket::bind("127.0.0.1:0").unwrap();
        let direct = UdpSocket::bind("127.0.0.1:0").unwrap();
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        for socket in [&relay, &direct, &wg] {
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
        }
        let bridge = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        bridge.set_nonblocking(true).unwrap();
        let wg_port = wg.local_addr().unwrap().port();
        let local_id = Uuid::new_v4();
        let mut peer = test_peer();
        peer.enabled = !local_enabled;
        let mut directory = Directory {
            node_id: "gateway".into(),
            rate_limit: NodeRateLimit {
                upload_mbps: 1,
                download_mbps: 1,
            },
            relay_node_id: "relay".into(),
            relay_rate_limit: NodeRateLimit {
                upload_mbps: 3,
                download_mbps: 4,
            },
            device_id: local_id,
            relay_endpoint: relay.local_addr().unwrap(),
            relay_token: "test-relay".into(),
            peers: vec![peer.clone()],
            refresh_ms: 1000,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let enabled = Arc::new(AtomicBool::new(local_enabled));
        let feature = Arc::clone(&enabled);
        let statuses = Arc::new(Mutex::new(vec![]));
        let output = Arc::clone(&statuses);
        let limits = RateLimiter::new(NodeRateLimit::default());
        let worker_limits = Arc::clone(&limits);
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            run(
                local,
                None,
                wg_port,
                stopped,
                feature,
                rx,
                output,
                Arc::new(Mutex::new(Candidates::default())),
                worker_limits,
                Arc::new(Mutex::default()),
            )
        });
        let outcome = std::panic::catch_unwind(move || {
            let update = |directory: Directory, lease: Duration| {
                tx.send(Update {
                    lease: Some((directory, Instant::now() + lease)),
                    bridges: HashMap::from([(peer.device_id, Arc::clone(&bridge))]),
                })
                .unwrap()
            };
            let assert_quiet = |socket: &UdpSocket| {
                socket
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap();
                let error = socket.recv_from(&mut [0; MAX_DATAGRAM]).unwrap_err();
                assert!(matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ));
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
            };
            let mut buf = [0; MAX_DATAGRAM];
            update(directory.clone(), Duration::from_secs(10));
            let (n, _) = relay.recv_from(&mut buf).unwrap();
            assert_eq!(
                Packet::verify(&buf[..n], &directory.relay_token)
                    .unwrap()
                    .kind,
                REGISTER
            );
            assert_eq!(limits.limits(), NodeRateLimit::default());
            let data = |seq| {
                encode(
                    DATA,
                    peer.device_id,
                    local_id,
                    seq,
                    b"encrypted test data",
                    &peer.secret,
                )
            };
            direct.send_to(&data(1), endpoint).unwrap();
            direct
                .send_to(
                    &encode(
                        PROBE,
                        peer.device_id,
                        local_id,
                        unix_ms(),
                        &[],
                        &peer.secret,
                    ),
                    endpoint,
                )
                .unwrap();
            assert_quiet(&wg);
            assert_quiet(&direct);
            relay.send_to(&data(1), endpoint).unwrap();
            let (n, _) = wg.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], b"encrypted test data");
            let (n, _) = relay.recv_from(&mut buf).unwrap();
            let ack = Packet::verify(&buf[..n], &directory.relay_token).unwrap();
            assert_eq!(ack.kind, RELAY);
            assert_eq!(Packet::verify(ack.payload, &peer.secret).unwrap().kind, ACK);

            enabled.store(true, Ordering::Release);
            directory.peers[0].enabled = true;
            directory.relay_token = "new-test-relay".into();
            update(directory.clone(), Duration::from_millis(750));
            let (n, _) = relay.recv_from(&mut buf).unwrap();
            assert_eq!(
                Packet::verify(&buf[..n], &directory.relay_token)
                    .unwrap()
                    .kind,
                REGISTER
            );
            direct.send_to(&data(2), endpoint).unwrap();
            let (n, _) = wg.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], b"encrypted test data");
            let (n, _) = direct.recv_from(&mut buf).unwrap();
            let ack = Packet::verify(&buf[..n], &peer.secret).unwrap();
            assert_eq!((ack.kind, ack.sequence), (ACK, 2));
            let until = Instant::now() + Duration::from_secs(2);
            while !statuses.lock().unwrap().iter().any(|p| p.path == "direct") {
                assert!(Instant::now() < until, "direct path was not confirmed");
                std::thread::sleep(Duration::from_millis(10));
            }
            let stats = statuses.lock().unwrap()[0].clone();
            assert_eq!(stats.relay_rx_bytes, 19);
            assert_eq!(stats.direct_rx_bytes, 19);
            while !statuses.lock().unwrap().is_empty() {
                assert!(Instant::now() < until, "expired lease retained the link");
                std::thread::sleep(Duration::from_millis(10));
            }
            direct.send_to(&data(3), endpoint).unwrap();
            relay.send_to(&data(3), endpoint).unwrap();
            assert_quiet(&wg);
        });
        stop.store(true, Ordering::Release);
        worker.join().unwrap();
        outcome.unwrap();
    }
}
#[test]
fn relay_shares_only_the_matching_physical_nodes_bucket() {
    let gateway = RateLimiter::new(NodeRateLimit {
        upload_mbps: 1,
        download_mbps: 2,
    });
    let independent = RateLimiter::new(Default::default());
    let mut d = Directory {
        node_id: "a".into(),
        rate_limit: gateway.limits(),
        relay_node_id: "b".into(),
        relay_rate_limit: NodeRateLimit {
            upload_mbps: 3,
            download_mbps: 4,
        },
        device_id: Uuid::new_v4(),
        relay_endpoint: "192.0.2.1:51840".parse().unwrap(),
        relay_token: "fixture".into(),
        peers: vec![],
        refresh_ms: 1000,
    };
    let selected = relay_budget(&d, &gateway, &independent);
    assert!(Arc::ptr_eq(&selected, &independent));
    assert_eq!(selected.limits(), d.relay_rate_limit);
    assert_eq!(gateway.limits(), d.rate_limit);
    d.relay_node_id = "a".into();
    d.relay_rate_limit = d.rate_limit;
    let shared = relay_budget(&d, &gateway, &independent);
    assert!(Arc::ptr_eq(&shared, &gateway));
    assert_eq!(shared.limits(), d.rate_limit);
    d.node_id.clear();
    d.relay_node_id.clear();
    assert!(Arc::ptr_eq(
        &relay_budget(&d, &gateway, &independent),
        &independent
    ));
}
