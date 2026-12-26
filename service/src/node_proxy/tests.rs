use super::*;
use pmman_protocol::NodeRateLimit;
use std::sync::{mpsc, Mutex};
use std::time::Instant;

#[test]
fn proxy_drop_cancels_pending_upload_and_releases_status_lock() {
    assert_drop_cancels_pending_packet(Direction::Upload);
}

#[test]
fn proxy_drop_cancels_pending_download_and_releases_status_lock() {
    assert_drop_cancels_pending_packet(Direction::Download);
}

fn assert_drop_cancels_pending_packet(direction: Direction) {
    let remote = UdpSocket::bind("127.0.0.1:0").unwrap();
    let remote_endpoint = remote.local_addr().unwrap();
    let wireguard = UdpSocket::bind("127.0.0.1:0").unwrap();
    let wireguard_endpoint = wireguard.local_addr().unwrap();
    let local = UdpSocket::bind("127.0.0.1:0").unwrap();
    local.set_nonblocking(true).unwrap();
    let endpoint = local.local_addr().unwrap();
    let underlay_v4 = UdpSocket::bind("127.0.0.1:0").unwrap();
    underlay_v4.set_nonblocking(true).unwrap();
    // Keep a receive-side clone to observe that the proxy consumed the queued
    // packet before Drop. This avoids relying on an arbitrary sleep.
    let observed = match direction {
        Direction::Upload => local.try_clone().unwrap(),
        Direction::Download => underlay_v4.try_clone().unwrap(),
    };
    // Keep the datagram below the platform's maximum UDP payload. Some
    // WSL kernels reject a maximum-sized payload during peek even though
    // send_to reports success, which makes this lifecycle test flaky
    // before the worker is started.
    let packet = vec![0u8; 60_000];
    match direction {
        Direction::Upload => wireguard.send_to(&packet, endpoint).unwrap(),
        Direction::Download => remote
            .send_to(&packet, underlay_v4.local_addr().unwrap())
            .unwrap(),
    };
    let limits = RateLimiter::new(NodeRateLimit {
        upload_mbps: 1,
        download_mbps: 1,
    });
    let proxy = NodeProxy::with_sockets(
        local,
        underlay_v4,
        remote_endpoint,
        wireguard_endpoint,
        limits,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match observed.peek_from(&mut [0u8; 65_535]) {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Ok(_) => {
                assert!(
                    Instant::now() < deadline,
                    "proxy did not receive the packet"
                );
                std::thread::yield_now();
            }
            Err(error) => panic!("observe proxy receive failed: {error}"),
        }
    }
    let state = Arc::new(Mutex::new(Some(proxy)));
    let drop_state = Arc::clone(&state);
    let (dropping, drop_started) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    let dropper = std::thread::spawn(move || {
        let mut guard = drop_state.lock().unwrap();
        dropping.send(()).unwrap();
        // Match cleanup at the call site: Drop runs with state locked.
        drop(guard.take());
        drop(guard);
        let _ = done.send(());
    });
    drop_started.recv_timeout(Duration::from_secs(3)).unwrap();
    let (status_done, status_completed) = mpsc::channel();
    let status = std::thread::spawn(move || {
        let disconnected = state.lock().unwrap().is_none();
        let _ = status_done.send(disconnected);
    });
    completed.recv_timeout(Duration::from_millis(250)).unwrap();
    assert!(status_completed
        .recv_timeout(Duration::from_millis(250))
        .unwrap());
    dropper.join().unwrap();
    status.join().unwrap();
    let receiver = match direction {
        Direction::Upload => remote,
        Direction::Download => wireguard,
    };
    receiver
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let error = receiver.recv_from(&mut [0u8; 65_535]).unwrap_err();
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
}

#[test]
fn proxy_drop_joins_an_idle_worker() {
    let proxy = NodeProxy::start(
        "127.0.0.1:9",
        51820,
        RateLimiter::new(NodeRateLimit::default()),
    )
    .unwrap();
    let (done, completed) = mpsc::channel();
    let dropper = std::thread::spawn(move || {
        drop(proxy);
        let _ = done.send(());
    });
    completed.recv_timeout(Duration::from_millis(250)).unwrap();
    dropper.join().unwrap();
}

#[test]
fn proxy_prefers_ipv4_for_dual_stack_node() {
    let selected = choose_remote_endpoint(vec![
        "[2001:db8::10]:51820".parse().unwrap(),
        "192.0.2.10:51820".parse().unwrap(),
    ])
    .unwrap();
    assert!(selected.is_ipv4());
}

#[test]
fn proxy_keeps_ipv6_when_it_is_the_only_endpoint() {
    let selected = choose_remote_endpoint(vec!["[2001:db8::10]:51820".parse().unwrap()]).unwrap();
    assert!(selected.is_ipv6());
}

#[test]
fn proxy_binds_loopback_and_preserves_limited_endpoint() {
    let limits = RateLimiter::new(NodeRateLimit {
        upload_mbps: 1,
        download_mbps: 2,
    });
    let proxy = NodeProxy::start("127.0.0.1:9", 51820, limits).unwrap();
    assert!(proxy.endpoint().ip().is_loopback());
}

#[test]
fn proxy_forwards_between_loopback_wireguard_and_public_underlay() {
    let remote = UdpSocket::bind("127.0.0.1:0").unwrap();
    remote.set_nonblocking(true).unwrap();
    let remote_endpoint = remote.local_addr().unwrap();
    let wireguard = UdpSocket::bind("127.0.0.1:0").unwrap();
    let wireguard_port = wireguard.local_addr().unwrap().port();
    wireguard
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let proxy = NodeProxy::start(
        &remote_endpoint.to_string(),
        wireguard_port,
        RateLimiter::new(NodeRateLimit::default()),
    )
    .unwrap();
    wireguard
        .send_to(b"wireguard-to-node", proxy.endpoint())
        .unwrap();
    let mut packet = [0u8; 64];
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let (size, source) = loop {
        match remote.recv_from(&mut packet) {
            Ok(value) => break value,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "fake node receive timed out"
                );
                std::thread::sleep(Duration::from_millis(2))
            }
            Err(error) => panic!("fake node receive failed: {error}"),
        }
    };
    assert_eq!(&packet[..size], b"wireguard-to-node");
    remote.send_to(b"node-to-wireguard", source).unwrap();
    let (size, _) = wireguard.recv_from(&mut packet).unwrap();
    assert_eq!(&packet[..size], b"node-to-wireguard");
}

#[test]
fn one_throttled_direction_cannot_delay_the_other() {
    for blocked in [Direction::Upload, Direction::Download] {
        let remote = UdpSocket::bind("127.0.0.1:0").unwrap();
        let wireguard = UdpSocket::bind("127.0.0.1:0").unwrap();
        let proxy = NodeProxy::start(
            &remote.local_addr().unwrap().to_string(),
            wireguard.local_addr().unwrap().port(),
            RateLimiter::new(NodeRateLimit {
                upload_mbps: 1,
                download_mbps: 1,
            }),
        )
        .unwrap();
        let local = proxy.endpoint();
        let outer = proxy.sockets.underlay.local_addr().unwrap();
        let (sender, destination, observed, reverse, reverse_endpoint) = match blocked {
            Direction::Upload => (&wireguard, local, &proxy.sockets.local, &remote, outer),
            Direction::Download => (&remote, outer, &proxy.sockets.underlay, &wireguard, local),
        };
        sender.send_to(&[7; 60_000], destination).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut buf = [0; 65535];
        loop {
            match observed.peek_from(&mut buf) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Ok(_) if Instant::now() < deadline => std::thread::yield_now(),
                other => panic!("proxy did not take pending datagram: {other:?}"),
            }
        }
        // Even a full 16 KiB bucket needs 349 ms at 1 Mbps for this frame.
        // A separate reverse-direction consumer should pass a short packet
        // before then, with the original datagram still awaiting admission.
        sender
            .set_read_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        reverse.send_to(b"response", reverse_endpoint).unwrap();
        let (size, _) = sender.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..size], b"response");
        reverse.set_nonblocking(true).unwrap();
        assert_eq!(
            reverse.peek_from(&mut buf).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        proxy.set_limits(NodeRateLimit::default());
        reverse.set_nonblocking(false).unwrap();
        reverse
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (size, _) = reverse.recv_from(&mut buf).unwrap();
        assert_eq!(size, 60_000);
        assert!(buf[..size].iter().all(|byte| *byte == 7));
    }
}

#[test]
fn rejects_other_loopback_ports_before_charging_the_node() {
    let remote = UdpSocket::bind("127.0.0.1:0").unwrap();
    let wireguard = UdpSocket::bind("127.0.0.1:0").unwrap();
    let unrelated = UdpSocket::bind("127.0.0.1:0").unwrap();
    let proxy = NodeProxy::start(
        &remote.local_addr().unwrap().to_string(),
        wireguard.local_addr().unwrap().port(),
        RateLimiter::new(NodeRateLimit {
            upload_mbps: 1,
            download_mbps: 1,
        }),
    )
    .unwrap();
    unrelated.send_to(&[4; 60_000], proxy.endpoint()).unwrap();
    wireguard.send_to(b"wireguard", proxy.endpoint()).unwrap();
    remote
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let mut buffer = [0; 65535];
    let (size, _) = remote.recv_from(&mut buffer).unwrap();
    assert_eq!(&buffer[..size], b"wireguard");
}

#[test]
fn late_refresh_does_not_keep_owned_ports_open_or_rebind_new_session() {
    let proxy = NodeProxy::start(
        "127.0.0.1:9",
        51820,
        RateLimiter::new(NodeRateLimit::default()),
    )
    .unwrap();
    let endpoint = proxy.endpoint();
    let outer = proxy.sockets.underlay.local_addr().unwrap();
    let refresh = proxy.underlay_refresh();
    drop(proxy);
    let _reused_local = UdpSocket::bind(endpoint).unwrap();
    let _reused_outer = UdpSocket::bind(outer).unwrap();
    refresh().unwrap();
}

#[test]
fn ipv6_node_uses_one_ipv6_underlay_and_the_ipv4_wireguard_bridge() {
    let remote = UdpSocket::bind("[::1]:0").unwrap();
    let wireguard = UdpSocket::bind("127.0.0.1:0").unwrap();
    let proxy = NodeProxy::start(
        &remote.local_addr().unwrap().to_string(),
        wireguard.local_addr().unwrap().port(),
        RateLimiter::new(NodeRateLimit::default()),
    )
    .unwrap();
    remote
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    wireguard
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    wireguard.send_to(b"out", proxy.endpoint()).unwrap();
    let mut buffer = [0; 8];
    let (size, source) = remote.recv_from(&mut buffer).unwrap();
    assert!(source.is_ipv6());
    assert_eq!(&buffer[..size], b"out");
    remote.send_to(b"back", source).unwrap();
    let (size, source) = wireguard.recv_from(&mut buffer).unwrap();
    assert_eq!(source, proxy.endpoint());
    assert_eq!(&buffer[..size], b"back");
}
