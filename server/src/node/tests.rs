use super::*;

#[cfg(unix)]
#[path = "poll_tests.rs"]
mod poll_tests;

#[cfg(unix)]
#[path = "gateway_address_tests.rs"]
mod gateway_address_tests;
#[cfg(unix)]
#[path = "route_recovery_tests.rs"]
mod route_recovery;

#[test]
fn master_http_is_limited_to_loopback_development_addresses() {
    assert!(validate_master_url("https://network.pmman.tech").is_ok());
    assert!(validate_master_url("http://127.0.0.1:8080").is_ok());
    assert!(validate_master_url("http://[::1]:8080").is_ok());
    assert!(validate_master_url("http://network.pmman.tech").is_err());
    assert!(validate_master_url("http://user:pass@127.0.0.1:8080").is_err());
}

// These fake CLIs touch only temporary files, never a real interface/route.
#[cfg(unix)]
pub(super) struct KernelFixture {
    pub(super) path: std::path::PathBuf,
    pub(super) state: NodeState,
    relay: RwLock<RelayRegistry>,
    id: Uuid,
}

#[cfg(unix)]
impl KernelFixture {
    pub(super) fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let path = env::temp_dir().join(format!("pmman-node-lease-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("kernel"),
            "old-key\t10.88.0.10/32, fd88:1000::a/128\n",
        )
        .unwrap();
        let wg = path.join("wg");
        fs::write(
            &wg,
            r#"#!/bin/sh
d=${0%/*}
printf '%s\n' "$*" >> "$d/wg-log"
[ "$2" = pmman-test ] || exit 97
if [ "$5" = allowed-ips ] && [ -f "$d/slow-install" ]; then sleep 0.15; fi
if [ "$1" = show ] && [ "$3" = public-key ]; then
    cat "$d/public-key"
elif [ "$1" = set ] && [ "$3" = private-key ]; then
    [ ! -f "$d/fail-configure" ] || exit 98
elif [ "$1" = show ]; then
    cat "$d/kernel"
elif [ "$5" = remove ]; then
    if [ -f "$d/fail-remove" ]; then echo 'mock removal failure' >&2; exit 1; fi
    awk -v key="$4" '$1 != key' "$d/kernel" > "$d/next"
    mv "$d/next" "$d/kernel"
else
    awk -v key="$4" '$1 != key' "$d/kernel" > "$d/next"
    printf '%s\t%s\n' "$4" "$6" >> "$d/next"
    mv "$d/next" "$d/kernel"
fi
"#,
        )
        .unwrap();
        fs::set_permissions(&wg, fs::Permissions::from_mode(0o700)).unwrap();
        let ip = path.join("ip");
        fs::write(
                &ip,
                r#"#!/bin/sh
d=${0%/*}
printf '%s\n' "$*" >> "$d/ip-log"
    if [ "$1" = -N ]; then
        [ ! -f "$d/fail-inventory" ] || exit 98
        shift
    fi
    if [ "$*" = "-j address show dev pmman-test" ]; then
        [ ! -f "$d/fail-address-list" ] || exit 98
        if [ -f "$d/bad-address-list" ]; then cat "$d/bad-address-list"; exit; fi
        touch "$d/addresses"
        printf '[{"ifname":"pmman-test","addr_info":['
        awk -F/ 'NF==2 {printf "%s{\"local\":\"%s\",\"prefixlen\":%s}",sep,$1,$2; sep=","}' "$d/addresses"
        printf ']}]\n'
    elif [ "$1" = -j ]; then
        if [ "$3" = address ]; then
            if [ "$2" = -4 ]; then echo '[{"ifname":"eth0","addr_info":[{"local":"192.0.2.10","scope":"global"}]}]'; else echo '[{"ifname":"eth0","addr_info":[{"local":"2001:db8::10","scope":"global"}]}]'; fi
        elif [ "$3" = rule ] && [ -f "$d/rule-json" ]; then cat "$d/rule-json"
        elif [ "$3" = route ] && [ "$6" = main ]; then
            if [ "$2" = -4 ]; then echo '[{"dst":"default","dev":"eth0","gateway":"192.0.2.1","prefsrc":"192.0.2.10"}]'; else echo '[{"dst":"default","dev":"eth0","gateway":"2001:db8::1","prefsrc":"2001:db8::10"}]'; fi
        elif [ "$3" = route ] && [ -f "$d/route-json" ]; then cat "$d/route-json"
        else echo '[]'; fi
    elif [ "$1" = link ]; then
        [ "$4" = pmman-test ] || exit 97
        case "$2" in
            show) [ -f "$d/public-key" ] || exit 1 ;;
            set) printf '%s\n' "$5" > "$d/link-state" ;;
        esac
    elif { [ "$1" = -4 ] || [ "$1" = -6 ]; } && [ "$2" = address ]; then
        if [ "$3" = show ]; then
            if [ "$1" = -4 ]; then echo '2: eth0    inet 192.0.2.10/24 scope global'; else echo '2: eth0    inet6 2001:db8::10/64 scope global'; fi
        else
            [ "$5" = dev ] && [ "$6" = pmman-test ] || exit 97
            [ ! -f "$d/fail-address-$3" ] || exit 98
            [ ! -f "$d/skip-address-$3" ] || exit 0
            touch "$d/addresses"
            awk -v cidr="$4" '$0 != cidr' "$d/addresses" > "$d/addresses.next"
            if [ "$3" = replace ]; then printf '%s\n' "$4" >> "$d/addresses.next"; fi
            mv "$d/addresses.next" "$d/addresses"
        fi
    elif { [ "$1" = -4 ] || [ "$1" = -6 ]; } && [ "$2" = route ] && [ "$3" = get ]; then
        if [ "$1" = -4 ]; then echo '1.1.1.1 via 192.0.2.1 dev eth0 src 192.0.2.10'; else echo '2001:4860:4860::8888 via 2001:db8::1 dev eth0 src 2001:db8::10'; fi
    elif { [ "$1" = -4 ] || [ "$1" = -6 ]; } && [ "$2" = rule ] && [ "$5" = 9000 ]; then
        [ ! -f "$d/fail-routing" ] || exit 98
    elif { [ "$1" = -4 ] || [ "$1" = -6 ]; } && [ "$2" = route ] && { [ "$4" = default ] || [ "$4" = unreachable ]; }; then
        [ ! -f "$d/fail-routing" ] || exit 98
    elif { [ "$1" = -4 ] || [ "$1" = -6 ]; } && [ "$2" = rule ]; then
        [ "$5" = 10000 ] || exit 97
        case "$9" in 51820|51821|ospf_return) ;; *) exit 97;; esac
        if [ "$3" = del ] && [ -f "$d/fail-rule" ]; then echo 'mock policy failure' >&2; exit 1; fi
        if [ "$3" = add ] && [ "$1" = -6 ] && [ -f "$d/fail-install" ]; then echo 'mock install failure' >&2; exit 1; fi
    else
        [ "$6" = pmman-test ] || exit 97
        case "$8" in 51820|51821|ospf_return) ;; *) exit 97;; esac
        if [ "$3" = del ] && [ -f "$d/fail-route" ]; then echo 'mock route failure' >&2; exit 1; fi
        if [ "$3" = del ] && [ -f "$d/missing-route" ]; then echo 'RTNETLINK answers: No such process' >&2; exit 2; fi
        if [ "$3" = replace ] && [ "$(cat "$d/link-state" 2>/dev/null)" = down ]; then echo 'Error: Device for nexthop is not up.' >&2; exit 2; fi
    fi
"#,
            )
            .unwrap();
        fs::set_permissions(&ip, fs::Permissions::from_mode(0o700)).unwrap();
        let nft = path.join("nft");
        fs::write(
            &nft,
            r#"#!/bin/sh
d=${0%/*}
if [ "$1" = -f ]; then
    cat "$2" >> "$d/nft-log"
    [ ! -f "$d/fail-nft" ] || exit 98
elif [ "$1" = list ]; then
    exit 1
fi
"#,
        )
        .unwrap();
        fs::set_permissions(&nft, fs::Permissions::from_mode(0o700)).unwrap();
        let config = NodeConfig {
            node_id: "test".into(),
            name: "test".into(),
            probe_endpoint: "192.0.2.1:51840".into(),
            wireguard_endpoint: "192.0.2.1:51830".into(),
            region: None,
            master_url: "https://invalid.example".into(),
            node_token: "test-only".into(),
            probe_listen: "127.0.0.1:0".parse().unwrap(),
            interface: "pmman-test".into(),
            private_key_path: path.join("private.key").to_string_lossy().into_owned(),
            ipv4_address: Some("10.88.0.1/24".into()),
            ipv6_address: Some("fd88:1000::1/64".into()),
            bootstrap_addresses: Vec::new(),
            listen_port: 51830,
            server_public_key: "test".into(),
            wg_binary: wg.to_str().unwrap().into(),
            nft_binary: nft.to_str().unwrap().into(),
            forward_table: forward_table_name("test", "legacy").unwrap(),
            command_deadline: None,
            route_table: Some("51820".into()),
            ip_binary: ip.to_str().unwrap().into(),
            ipv4_split_routes_file: None,
            ipv6_split_routes_file: None,
            dns_ipv4: None,
            dns_ipv6: None,
            pmmandns_upstreams: Vec::new(),
            pmmandns_domestic_upstreams: Vec::new(),
            pmmandns_foreign_upstreams: Vec::new(),
            pmmandns_domestic_rules_file: None,
            pmmandns_foreign_rules_file: None,
            pmmandns_default_group: "foreign".into(),
            release_version: None,
            binary_path: path.join("pmman-node").to_string_lossy().into_owned(),
            version_path: path.join("version").to_string_lossy().into_owned(),
            geosite_cache_path: path.join("geosite.dat"),
            service_name: "pmman-node-test".into(),
        };
        Self {
            path,
            id: Uuid::new_v4(),
            relay: RwLock::new(RelayRegistry::default()),
            state: NodeState {
                config: Arc::new(RwLock::new(config)),
                peers: Arc::new(RwLock::new(HashMap::new())),
                pmmandns: Arc::new(PmmanDnsRuntime::new(Vec::new()).unwrap()),
                authorization: Arc::new(Mutex::new(AuthorizationState::default())),
            },
        }
    }
    fn heartbeat(&self, key: &str) -> NodeHeartbeatResponse {
        NodeHeartbeatResponse {
            gateway_transition: None,
            cleanup_only: false,
            route_table: Some("51820".into()),
            network: NodeNetworkConfig::default(),
            relay_peers: vec![RelayPeer {
                device_id: self.id,
                token: "test-relay".into(),
            }],
            active: vec![ActiveNodePeer {
                device_id: self.id,
                public_key: key.into(),
                ipv4: "10.88.0.10/32".into(),
                ipv6: "fd88:1000::a/128".into(),
                config_version: 1,
            }],
            release: None,
            geosite: None,
            port_forwards: Vec::new(),
            revoked_forward_ids: Vec::new(),
            port_forward_snat_ipv4: None,
        }
    }
    fn lease_start(&self) -> Instant {
        self.state
            .authorization
            .lock()
            .unwrap()
            .last_heartbeat
            .unwrap()
    }
    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.path.join(file)).unwrap_or_default()
    }
}
#[cfg(unix)]
impl Drop for KernelFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(unix)]
#[test]
fn dns_config_directory_does_not_collide_with_legacy_binary() {
    let f = KernelFixture::new();
    let legacy = f.path.join("pmmandns");
    fs::write(&legacy, b"old binary").unwrap();
    let directory = PmmanDnsRuntime::default_config_directory(&f.state.config.read().unwrap());
    fs::create_dir_all(&directory).unwrap();
    assert_eq!(directory, f.path.join("pmmandns-config"));
    assert_eq!(fs::read(&legacy).unwrap(), b"old binary");
}

#[cfg(unix)]
#[test]
fn gateway_dns_without_upstreams_is_not_silently_disabled() {
    let f = KernelFixture::new();
    let network = NodeNetworkConfig {
        gateway_ipv4: Some("10.88.0.1/24".into()),
        dns_servers: vec!["10.88.0.1".into()],
        ..Default::default()
    };
    let error = f
        .state
        .pmmandns
        .update(&f.state.config.read().unwrap(), &network, &[])
        .unwrap_err();
    assert!(error.contains("未配置 pmmandns 上游"));
}

#[cfg(unix)]
#[test]
fn master_loss_expires_kernel_peers_routes_and_relay_at_finite_deadline() {
    use pmman_protocol::p2p::{encode, unix_ms, REGISTER};
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, f.heartbeat("old-key"));
    let seen = f.lease_start();
    let register = encode(REGISTER, f.id, Uuid::nil(), unix_ms(), &[], "test-relay");
    let source = "192.0.2.10:3000".parse().unwrap();
    assert!(f.relay.write().unwrap().handle(&register, source).is_some());
    expire_authorization(
        &f.state,
        &f.relay,
        seen + MASTER_AUTH_LEASE - Duration::from_millis(1),
    );
    assert!(f.read("kernel").contains("old-key"));
    assert_eq!(f.state.peers.read().unwrap().len(), 1);
    expire_authorization(&f.state, &f.relay, seen + MASTER_AUTH_LEASE);
    assert!(f.read("kernel").is_empty());
    assert!(f.state.peers.read().unwrap().is_empty());
    assert!(f.relay.write().unwrap().handle(&register, source).is_none());
    let auth = f.state.authorization.lock().unwrap();
    assert!(auth.report.applied.is_empty() && auth.report.cleanup_ok);
    assert_eq!(auth.last_heartbeat, Some(seen));
    let routes = f.read("ip-log");
    assert!(routes.contains("-4 route del 10.88.0.10/32 dev pmman-test table 51820"));
    assert!(routes.contains("-6 route del fd88:1000::a/128 dev pmman-test table 51820"));
    assert!(routes.contains("-4 rule del priority 10000 to 10.88.0.10/32 table 51820"));
    assert!(routes.contains("-6 rule del priority 10000 to fd88:1000::a/128 table 51820"));
}

#[cfg(unix)]
#[test]
fn startup_without_master_removes_kernel_peers_missing_from_memory() {
    let f = KernelFixture::new();
    assert!(f.state.peers.read().unwrap().is_empty());
    expire_authorization(&f.state, &f.relay, Instant::now());
    assert!(f.read("kernel").is_empty());
    assert!(f.state.authorization.lock().unwrap().report.cleanup_ok);
    assert!(f.read("ip-log").contains("route del"));
}

#[cfg(unix)]
#[test]
fn orphan_route_cleanup_is_retried_after_kernel_peer_is_already_gone() {
    let f = KernelFixture::new();
    fs::write(f.path.join("fail-route"), "fail").unwrap();
    expire_authorization(&f.state, &f.relay, Instant::now());
    assert!(f.read("kernel").is_empty());
    assert!(f.state.peers.read().unwrap().is_empty());
    assert_eq!(
        f.state.authorization.lock().unwrap().pending_cleanup.len(),
        1
    );
    assert_eq!(f.read("link-state").trim(), "down");
    let previous_attempts = f.read("ip-log").matches("route del").count();
    fs::remove_file(f.path.join("fail-route")).unwrap();
    expire_authorization(&f.state, &f.relay, Instant::now());
    let auth = f.state.authorization.lock().unwrap();
    assert!(auth.pending_cleanup.is_empty() && auth.report.cleanup_ok);
    assert!(f.read("ip-log").matches("route del").count() > previous_attempts);
}

#[cfg(unix)]
#[test]
fn missing_route_is_idempotent_during_cleanup() {
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, f.heartbeat("gone-route-key"));
    fs::write(f.path.join("missing-route"), "missing").unwrap();
    let seen = f.lease_start();
    expire_authorization(&f.state, &f.relay, seen + MASTER_AUTH_LEASE);
    let auth = f.state.authorization.lock().unwrap();
    assert!(auth.pending_cleanup.is_empty() && auth.report.cleanup_ok);
    assert!(f.read("kernel").is_empty());
}

#[cfg(unix)]
#[test]
fn route_recovery_recognizes_only_the_linux_down_device_error() {
    assert!(route_requires_link_up(
        "Error: Device for nexthop is not up."
    ));
    assert!(!route_requires_link_up("device pmman-test is not up"));
    assert!(!route_requires_link_up("nexthop is not up"));
}

#[cfg(unix)]
#[test]
fn fresh_heartbeat_renews_lease_and_restores_interface_after_restart() {
    let f = KernelFixture::new();
    expire_authorization(&f.state, &f.relay, Instant::now());
    assert_eq!(f.read("link-state").trim(), "down");
    // A prior process's quarantine has no in-memory flag after a restart.
    *f.state.authorization.lock().unwrap() = AuthorizationState::default();
    accept_heartbeat(&f.state, &f.relay, f.heartbeat("current-key"));
    assert_eq!(f.read("link-state").trim(), "up");
    let log = f.read("ip-log");
    assert!(log.contains("link set dev pmman-test up"));
    assert!(log.contains("-4 address replace 10.88.0.1/24 dev pmman-test"));
    assert!(log.contains("-6 address replace fd88:1000::1/64 dev pmman-test"));
    assert!(log.contains("-4 route replace 10.88.0.10/32 dev pmman-test table 51820 scope global"));
    assert!(
        log.contains("-6 route replace fd88:1000::a/128 dev pmman-test table 51820 scope global")
    );
    assert!(log.contains("-4 rule add priority 10000 to 10.88.0.10/32 table 51820"));
    assert!(log.contains("-6 rule add priority 10000 to fd88:1000::a/128 table 51820"));
    let old_seen = Instant::now() - Duration::from_secs(20);
    f.state.authorization.lock().unwrap().last_heartbeat = Some(old_seen);
    accept_heartbeat(&f.state, &f.relay, f.heartbeat("current-key"));
    expire_authorization(&f.state, &f.relay, old_seen + MASTER_AUTH_LEASE);
    assert!(f.read("kernel").contains("current-key"));
    assert_eq!(f.read("link-state").trim(), "up");
}

#[cfg(unix)]
#[test]
fn stuck_kernel_command_has_a_bounded_wait() {
    let started = Instant::now();
    let error = kernel_output(Command::new("sh").args(["-c", "exec sleep 30"]), None).unwrap_err();
    assert_eq!(error, "node kernel command timed out");
    assert!(started.elapsed() < KERNEL_COMMAND_TIMEOUT + Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn snapshot_expiring_during_slow_batch_never_restores_or_reports_authorization() {
    use pmman_protocol::p2p::{encode, unix_ms, REGISTER};
    let f = KernelFixture::new();
    fs::write(f.path.join("kernel"), "").unwrap();
    fs::write(f.path.join("slow-install"), "slow").unwrap();
    let mut heartbeat = f.heartbeat("key-0");
    for index in 1..8 {
        heartbeat.active.push(ActiveNodePeer {
            device_id: Uuid::new_v4(),
            public_key: format!("key-{index}"),
            ipv4: format!("10.88.0.{}/32", 10 + index),
            ipv6: format!("fd88:1000::{:x}/128", 10 + index),
            config_version: 1,
        });
    }
    // Leave a short *remaining* real lease, rather than sleeping 30 seconds.
    // Eight individually valid slow commands exceed that shared budget.
    let received = Instant::now() - MASTER_AUTH_LEASE + Duration::from_millis(400);
    let started = Instant::now();
    accept_heartbeat_at(&f.state, &f.relay, heartbeat, received);
    assert!(started.elapsed() < Duration::from_secs(2));
    let auth = f.state.authorization.lock().unwrap();
    assert_eq!(auth.last_heartbeat, Some(received));
    assert!(auth.expired(Instant::now()));
    assert!(auth.report.applied.is_empty() && !auth.report.cleanup_ok);
    assert_eq!(f.read("link-state").trim(), "down");
    assert!(!f.read("ip-log").contains("link set dev pmman-test up"));
    assert!(f.read("wg-log").matches("allowed-ips 10.").count() < 8);
    let register = encode(REGISTER, f.id, Uuid::nil(), unix_ms(), &[], "test-relay");
    assert!(f
        .relay
        .write()
        .unwrap()
        .handle(&register, "192.0.2.10:3000".parse().unwrap())
        .is_none());
}

#[cfg(unix)]
#[test]
fn failed_expiry_quarantines_retries_and_recovers_only_after_fresh_heartbeat() {
    for failure in ["fail-remove", "fail-route"] {
        let f = KernelFixture::new();
        accept_heartbeat(&f.state, &f.relay, f.heartbeat("old-key"));
        fs::write(f.path.join(failure), "fail").unwrap();
        let expired = f.lease_start() + MASTER_AUTH_LEASE;
        expire_authorization(&f.state, &f.relay, expired);
        assert_eq!(f.read("link-state").trim(), "down");
        assert!(!f.state.authorization.lock().unwrap().report.cleanup_ok);
        assert_eq!(f.state.peers.read().unwrap().len(), 1);
        fs::remove_file(f.path.join(failure)).unwrap();
        expire_authorization(&f.state, &f.relay, expired + Duration::from_secs(1));
        assert!(f.read("kernel").is_empty());
        assert!(f.state.peers.read().unwrap().is_empty());
        assert!(f.state.authorization.lock().unwrap().report.cleanup_ok);
        assert_eq!(f.read("link-state").trim(), "down");
        accept_heartbeat(&f.state, &f.relay, f.heartbeat("replacement-key"));
        assert_eq!(f.read("link-state").trim(), "up");
        assert!(!f.read("kernel").contains("old-key"));
        assert!(f.read("kernel").contains("replacement-key"));
        let auth = f.state.authorization.lock().unwrap();
        assert_eq!(auth.report.applied[0].public_key, "replacement-key");
        let log = f.read("ip-log");
        assert!(
            log.rfind("route replace").unwrap() < log.rfind("link set dev pmman-test up").unwrap()
        );
    }
}

#[test]
fn continuous_heartbeats_cannot_extend_a_failed_revocation() {
    use pmman_protocol::p2p::{encode, unix_ms, REGISTER};
    for failure in ["fail-remove", "fail-route"] {
        let f = KernelFixture::new();
        let mut first = f.heartbeat("old-key");
        first.port_forwards.push(fixture_forward(false));
        accept_heartbeat(&f.state, &f.relay, first);
        assert_eq!(f.read("link-state").trim(), "up");
        assert!(f.read("nft-log").contains("dnat to"));
        fs::write(f.path.join(failure), "fail").unwrap();
        fs::write(f.path.join("nft-log"), "").unwrap();
        for _ in 0..2 {
            let mut next = f.heartbeat("new-key");
            next.route_table = Some("51821".into());
            next.port_forwards.push(fixture_forward(false));
            accept_heartbeat(&f.state, &f.relay, next);
            let auth = f.state.authorization.lock().unwrap();
            assert!(!auth.report.cleanup_ok);
            assert_eq!(auth.report.route_table.as_deref(), Some("51820"));
            assert!(auth.report.applied.is_empty() && auth.report.applied_port_forwards.is_empty());
            assert!(f.read("wg-log").contains("peer old-key remove"));
            assert!(!f.read("kernel").contains("new-key"));
            if failure == "fail-route" {
                assert!(f.read("kernel").is_empty());
            }
            assert_eq!(f.read("link-state").trim(), "down");
            let nft = f.read("nft-log");
            assert!(nft.contains("flush chain ip pmman_network_port_forward prerouting"));
            assert!(nft.contains("flush chain ip6 pmman_network_port_forward prerouting"));
            assert!(!nft.contains("dnat to"));
            let register = encode(REGISTER, f.id, Uuid::nil(), unix_ms(), &[], "test-relay");
            assert!(f
                .relay
                .write()
                .unwrap()
                .handle(&register, "192.0.2.10:3000".parse().unwrap())
                .is_none());
        }
        fs::remove_file(f.path.join(failure)).unwrap();
        accept_heartbeat(&f.state, &f.relay, f.heartbeat("new-key"));
        assert_eq!(f.read("link-state").trim(), "up");
        assert!(!f.read("kernel").contains("old-key"));
        assert_eq!(
            f.state.authorization.lock().unwrap().report.applied[0].public_key,
            "new-key"
        );
    }
}

#[test]
fn failed_policy_or_gateway_neither_installs_nor_acknowledges_a_peer() {
    for dns_failure in [false, true] {
        let f = KernelFixture::new();
        accept_heartbeat(&f.state, &f.relay, f.heartbeat("old-key"));
        let mut snapshot = f.heartbeat("replacement-key");
        if dns_failure {
            snapshot.network.gateway_ipv4 = Some("10.88.0.1/24".into());
            snapshot.network.dns_servers = vec!["10.88.0.1".into()];
        } else {
            snapshot.network.gateway_ipv6 = Some("10.88.0.1/24".into());
        }
        snapshot.port_forwards.push(fixture_forward(false));
        snapshot.revoked_forward_ids.push("revoked-id".into());
        accept_heartbeat(&f.state, &f.relay, snapshot);
        {
            let auth = f.state.authorization.lock().unwrap();
            assert!(!auth.report.cleanup_ok);
            assert!(auth.report.applied.is_empty() && auth.report.applied_port_forwards.is_empty());
            assert!(auth.report.released_forward_ids.is_empty());
            assert_eq!(auth.report.errors.len(), 1);
            assert_eq!(auth.report.errors[0].public_key, "replacement-key");
            assert_eq!(auth.report.port_forward_errors.len(), 1);
            assert_eq!(f.read("link-state").trim(), "down");
            assert!(f.read("kernel").is_empty());
            assert!(!f
                .read("wg-log")
                .contains("peer replacement-key allowed-ips"));
        }
        accept_heartbeat(&f.state, &f.relay, f.heartbeat("replacement-key"));
        assert!(f.state.authorization.lock().unwrap().report.cleanup_ok);
        assert!(f.read("kernel").contains("replacement-key"));
    }
}

#[test]
fn failed_nft_update_withholds_peer_and_release_confirmation() {
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, f.heartbeat("old-key"));
    fs::write(f.path.join("fail-nft"), "").unwrap();
    let mut snapshot = f.heartbeat("old-key");
    snapshot.revoked_forward_ids.push("revoked-id".into());
    accept_heartbeat(&f.state, &f.relay, snapshot);
    let auth = f.state.authorization.lock().unwrap();
    assert!(!auth.report.cleanup_ok && auth.report.applied.is_empty());
    assert!(auth.report.released_forward_ids.is_empty());
    assert_eq!(f.read("link-state").trim(), "down");
}

#[cfg(unix)]
#[test]
fn expiry_runs_while_master_request_is_still_blocked() {
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, f.heartbeat("old-key"));
    f.state.authorization.lock().unwrap().last_heartbeat = Some(Instant::now() - MASTER_AUTH_LEASE);
    // A network wait has no authorization/kernel gate, just like main.
    let (release, pending) = std::sync::mpsc::channel::<()>();
    let blocked_request = std::thread::spawn(move || pending.recv().unwrap());
    let state = f.state.clone();
    let relay = RwLock::new(RelayRegistry::default());
    std::thread::spawn(move || expire_authorization(&state, &relay, Instant::now()))
        .join()
        .unwrap();
    assert!(!blocked_request.is_finished());
    assert!(f.read("kernel").is_empty());
    release.send(()).unwrap();
    blocked_request.join().unwrap();
}

#[test]
fn udp_probe_echoes_only_fixed_size_protocol_packets() {
    let mut packet = [0u8; UDP_PING_SIZE];
    packet[..8].copy_from_slice(UDP_PING_MAGIC);
    packet[8..].copy_from_slice(Uuid::new_v4().as_bytes());
    assert_eq!(probe_response(&packet), Some(packet.as_slice()));
    assert!(probe_response(&packet[..8]).is_none());
    assert!(probe_response(&[0u8; UDP_PING_SIZE]).is_none());
    assert!(probe_response(&[0u8; UDP_PING_SIZE + 1]).is_none());
}

#[test]
fn startup_refuses_a_foreign_interface_before_any_kernel_write() {
    let fixture = KernelFixture::new();
    let config = fixture.state.config.read().unwrap();
    for identity in ["different-key", "(none)", ""] {
        fs::write(fixture.path.join("public-key"), identity).unwrap();
        assert!(ensure_wireguard_interface(&config).is_err());
    }
    assert!(!fixture.read("ip-log").contains("link set"));
    assert!(!fixture.read("ip-log").contains("link del"));
    assert!(!fixture.read("wg-log").contains("set pmman-test"));
    assert!(fixture.read("kernel").contains("old-key"));
    fs::write(
        fixture.path.join("public-key"),
        format!("{}\n", config.server_public_key),
    )
    .unwrap();
    ensure_wireguard_interface(&config).unwrap();
    assert!(fixture.read("ip-log").contains("mtu 1380 down"));
}

#[test]
fn failed_new_interface_configuration_is_rolled_back() {
    let fixture = KernelFixture::new();
    let config = fixture.state.config.read().unwrap();
    fs::write(fixture.path.join("fail-configure"), "").unwrap();
    assert!(ensure_wireguard_interface(&config).is_err());
    assert!(fixture.read("ip-log").contains("link add dev pmman-test"));
    assert!(fixture.read("ip-log").contains("link del dev pmman-test"));
}

#[test]
fn a_busy_or_colliding_probe_port_must_not_touch_the_gateway() {
    let fixture = KernelFixture::new();
    let mut config = fixture.state.config.read().unwrap().clone();
    let occupied = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    config.probe_listen = occupied.local_addr().unwrap();
    let relay = Arc::new(RwLock::new(RelayRegistry::default()));
    assert!(initialize_network(&config, Arc::clone(&relay)).is_err());
    config.probe_listen.set_port(config.listen_port);
    assert!(initialize_network(&config, relay).is_err());
    assert!(fixture.read("ip-log").is_empty());
    assert!(fixture.read("wg-log").is_empty());
}

#[test]
fn route_table_values_are_safe_for_ip_command_arguments() {
    assert_eq!(validate_route_table("51820").unwrap(), "51820");
    assert_eq!(validate_route_table("ospf_return").unwrap(), "ospf_return");
    assert!(validate_route_table("100; rm -rf /").is_err());
    assert!(validate_route_table("").is_err());
}

#[cfg(unix)]
#[test]
fn cloud_nat_port_forward_uses_kernel_ingress_address_when_eip_is_not_local() {
    let fixture = KernelFixture::new();
    let config = fixture.state.config.read().unwrap().clone();
    assert_eq!(
        nft_destination_address(&config, "198.51.100.10").unwrap(),
        "192.0.2.10"
    );
    assert_eq!(
        nft_destination_address(&config, "192.0.2.10").unwrap(),
        "192.0.2.10"
    );
}

#[test]
fn forwarding_snat_source_is_ipv4_only_and_uses_explicit_node_setting() {
    assert_eq!(
        validate_forward_snat_ipv4("172.20.60.97").unwrap(),
        "172.20.60.97"
    );
    assert!(validate_forward_snat_ipv4("2001:db8::1").is_err());
    assert!(validate_forward_snat_ipv4("172.20.60.97/32").is_err());
    assert!(validate_forward_snat_ipv4("127.0.0.1").is_err());

    let fixture = KernelFixture::new();
    let config = fixture.state.config.read().unwrap().clone();
    let mut report = NodeHeartbeatRequest::default();
    assert!(reconcile_port_forwards(
        &config,
        &[fixture_forward(false)],
        Some("172.20.60.98"),
        &mut report,
    ));
    assert!(report.port_forward_errors.is_empty());
    let nft = fixture.read("nft-log");
    assert!(nft.contains("snat to 172.20.60.98"));
    assert!(!nft.contains("masquerade"));

    let mut report = NodeHeartbeatRequest::default();
    assert!(reconcile_port_forwards(
        &config,
        &[fixture_forward(false)],
        Some("2001:db8::1"),
        &mut report,
    ));
    assert_eq!(report.port_forward_errors.len(), 1);
    assert!(report.port_forward_errors[0]
        .error
        .contains("IPv4 host address"));
}

fn fixture_forward(ipv6: bool) -> NodePortForward {
    NodePortForward {
        forward_id: if ipv6 { "test-v6" } else { "test-v4" }.into(),
        config_version: 1,
        protocols: vec![
            pmman_protocol::PortForwardProtocol::Tcp,
            pmman_protocol::PortForwardProtocol::Udp,
        ],
        listen_address: if ipv6 { "2001:db8:1::2" } else { "198.18.0.2" }.into(),
        listen_port: 50510,
        target_address: if ipv6 {
            "2001:db8:2::2"
        } else {
            "162.141.136.136"
        }
        .into(),
        target_port: 3000,
    }
}

#[cfg(unix)]
#[test]
fn forward_return_routing_precedes_nft_and_retains_stable_masked_marks() {
    let fixture = KernelFixture::new();
    let config = fixture.state.config.read().unwrap().clone();
    let forwards = vec![fixture_forward(false), fixture_forward(true)];
    let mut report = NodeHeartbeatRequest::default();
    assert!(reconcile_port_forwards(
        &config,
        &forwards,
        None,
        &mut report
    ));
    assert!(
        report.port_forward_errors.is_empty(),
        "{:?}",
        report
            .port_forward_errors
            .iter()
            .map(|e| &e.error)
            .collect::<Vec<_>>()
    );
    assert_eq!(report.applied_port_forwards.len(), 2);
    let journal = fs::read(format!("{}.port-forward-routing.json", config.version_path)).unwrap();
    let commands = fixture.read("ip-log");
    assert!(commands
        .contains("rule add priority 9000 fwmark 0x504d0000/0xffff0000 table 52100 protocol 242"));
    assert!(commands.contains(
        "route replace default via 192.0.2.1 dev eth0 onlink table 52100 proto 242 metric 10"
    ));
    assert!(
        commands.contains("route replace unreachable default table 52100 proto 242 metric 32760")
    );
    let nft = fixture.read("nft-log");
    assert!(nft.contains("iifname \"eth0\" ip daddr 192.0.2.10 tcp dport 50510 ct mark set (ct mark & 0xffff) | 0x504d0000"));
    assert!(nft.contains("ct direction reply ct status dnat"));
    assert!(nft.contains("meta mark set (meta mark & 0xffff) | 0x504d0000"));
    assert!(nft.contains("udp dport 50510"));
    assert!(nft.contains("snat to 10.88.0.1"));
    let mut second = NodeHeartbeatRequest::default();
    assert!(reconcile_port_forwards(
        &config,
        &forwards,
        None,
        &mut second
    ));
    assert_eq!(
        journal,
        fs::read(format!("{}.port-forward-routing.json", config.version_path)).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn forward_routing_conflict_or_install_failure_does_not_activate_dnat() {
    for mode in ["conflict", "install", "occupied"] {
        let fixture = KernelFixture::new();
        let config = fixture.state.config.read().unwrap().clone();
        match mode {
            "conflict" => fs::write(
                fixture.path.join("rule-json"),
                r#"[{"priority":9000,"src":"all","table":"123"}]"#,
            )
            .unwrap(),
            "occupied" => fs::write(
                fixture.path.join("route-json"),
                r#"[{"dst":"default","dev":"eth1","protocol":"static"}]"#,
            )
            .unwrap(),
            _ => fs::write(fixture.path.join("fail-routing"), "").unwrap(),
        }
        let mut report = NodeHeartbeatRequest::default();
        reconcile_port_forwards(&config, &[fixture_forward(false)], None, &mut report);
        assert_eq!(report.port_forward_errors.len(), 1, "{mode}");
        assert!(report.applied_port_forwards.is_empty());
        assert!(!fixture.read("nft-log").contains("dnat to"), "{mode}");
        assert!(!fixture.read("ip-log").contains("route flush"));
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Linux network namespace; scripts/verify-port-forward-routing.py"]
fn real_kernel_port_forward_return_routing() {
    assert_eq!(env::var("PMMAN_PF_KERNEL_FIXTURE").as_deref(), Ok("1"));
    let fixture = KernelFixture::new();
    let mut config = fixture.state.config.read().unwrap().clone();
    config.ip_binary = "ip".into();
    config.nft_binary = "nft".into();
    config.interface = "client0".into();
    config.version_path = env::var("PMMAN_PF_KERNEL_STATE").expect("isolated state path");
    let mut desired = if env::var("PMMAN_PF_KERNEL_STAGE").as_deref() == Ok("release") {
        vec![]
    } else {
        vec![fixture_forward(false), fixture_forward(true)]
    };
    if env::var("PMMAN_PF_KERNEL_STAGE").as_deref() == Ok("multi") {
        for (v6, address) in [(false, "198.18.1.2"), (true, "2001:db8:3::2")] {
            let mut forward = fixture_forward(v6);
            forward.forward_id.push_str("-second");
            forward.listen_address = address.into();
            desired.push(forward);
        }
    }
    let mut report = NodeHeartbeatRequest::default();
    assert!(reconcile_port_forwards(
        &config,
        &desired,
        None,
        &mut report
    ));
    assert!(
        report.port_forward_errors.is_empty(),
        "{:?}",
        report
            .port_forward_errors
            .iter()
            .map(|e| &e.error)
            .collect::<Vec<_>>()
    );
    assert_eq!(report.applied_port_forwards.len(), desired.len());
}

#[test]
fn host_routes_are_normalized_for_both_families() {
    assert_eq!(host_route("10.88.0.10", 32).unwrap(), "10.88.0.10/32");
    assert_eq!(host_route("10.88.0.10/32", 32).unwrap(), "10.88.0.10/32");
    assert_eq!(host_route("fd88:1000::a", 128).unwrap(), "fd88:1000::a/128");
    assert!(host_route("10.88.0.10/24", 32).is_err());
    assert!(host_route("not-an-ip", 128).is_err());
}

#[test]
fn split_route_parser_accepts_cnipgen_bird_and_cidr_lines() {
    let path = std::env::temp_dir().join(format!("pmman-split-routes-{}.conf", std::process::id()));
    fs::write(
        &path,
        "# generated by cnipgen\nroute 1.1.1.0/24 via \"eth0\";\n8.8.8.0/24\n",
    )
    .unwrap();
    let routes = split_routes_from_file(path.to_str().unwrap(), false).unwrap();
    let _ = fs::remove_file(&path);
    assert_eq!(routes, vec!["1.1.1.0/24", "8.8.8.0/24"]);
}

#[test]
fn empty_optional_split_route_file_is_treated_as_unconfigured() {
    let path = std::env::temp_dir().join(format!(
        "pmman-empty-split-routes-{}.conf",
        std::process::id()
    ));
    fs::write(&path, "\n# optional\n").unwrap();
    let routes = optional_split_routes_from_file(Some(path.to_str().unwrap()), false).unwrap();
    let _ = fs::remove_file(&path);
    assert!(routes.is_none());
}

#[test]
fn repeated_heartbeat_reads_kernel_and_only_repairs_changed_routes() {
    verify_stable_heartbeat(false);
}

#[test]
fn bare_master_addresses_do_not_reset_the_peer_or_its_routes_on_each_poll() {
    verify_stable_heartbeat(true);
}

fn verify_stable_heartbeat(bare: bool) {
    let f = KernelFixture::new();
    let snapshot = || {
        let mut next = f.heartbeat("old-key");
        if bare {
            next.active[0].ipv4 = "10.88.0.10".into();
            next.active[0].ipv6 = "fd88:1000::a".into();
        }
        next
    };
    accept_heartbeat(&f.state, &f.relay, snapshot());
    fs::write(
        f.path.join("route-json"),
        r#"[{"dst":"10.88.0.10","dev":"pmman-test","protocol":"243","flags":[]},{"dst":"fd88:1000::a","dev":"pmman-test","protocol":"243","flags":[]}]"#,
    )
    .unwrap();
    fs::write(f.path.join("rule-json"),r#"[{"priority":10000,"src":"all","dst":"10.88.0.10","table":"51820","protocol":"243"},{"priority":10000,"src":"all","dst":"fd88:1000::a","table":"51820","protocol":"243"}]"#).unwrap();
    let writes = || f.read("wg-log").matches("peer old-key allowed-ips").count();
    assert_eq!(writes(), 1);
    let initial = f.read("ip-log").len();
    for _ in 0..3 {
        accept_heartbeat(&f.state, &f.relay, snapshot());
        assert_eq!(writes(), 1);
    }
    assert!(!f.read("wg-log").contains("peer old-key remove"));
    let logged = f.read("ip-log");
    for mutation in [
        "rule add priority 10000",
        "rule del priority 10000",
        "route replace 10.88.0.10",
        "route del 10.88.0.10",
        "route replace fd88:1000::a",
        "route del fd88:1000::a",
    ] {
        assert!(!logged[initial..].contains(mutation), "{mutation}");
    }
    assert_eq!(
        f.state.authorization.lock().unwrap().report.applied.len(),
        1
    );
    fs::write(f.path.join("route-json"), "[]").unwrap();
    accept_heartbeat(&f.state, &f.relay, snapshot());
    assert_eq!(writes(), 2);
}
#[test]
fn invalid_gateway_pair_and_stale_response_cannot_change_configuration() {
    let f = KernelFixture::new();
    let mut h = f.heartbeat("old-key");
    h.network.gateway_ipv4 = Some("10.9.0.1/24".into());
    h.network.gateway_ipv6 = Some("10.9.0.1/24".into());
    assert!(
        apply_master_gateway_addresses(&mut f.state.config.write().unwrap(), &h.network, None)
            .is_err()
    );
    assert_eq!(
        f.state.config.read().unwrap().ipv4_address.as_deref(),
        Some("10.88.0.1/24")
    );
    h.network.gateway_ipv6 = None;
    accept_heartbeat_at(&f.state, &f.relay, h, Instant::now() - MASTER_AUTH_LEASE);
    assert_eq!(
        f.state.config.read().unwrap().ipv4_address.as_deref(),
        Some("10.88.0.1/24")
    );
    assert!(f.read("ip-log").is_empty());
}
#[test]
fn repeated_expiry_does_not_rewrite_a_clean_quarantined_interface() {
    let f = KernelFixture::new();
    expire_authorization(&f.state, &f.relay, Instant::now());
    let commands = f.read("ip-log");
    assert!(!commands.is_empty());
    expire_authorization(&f.state, &f.relay, Instant::now());
    assert_eq!(commands, f.read("ip-log"));
}

#[test]
fn isolated_forwarding_cannot_flush_other_nodes_or_the_legacy_table() {
    let fixture = KernelFixture::new();
    let mut config = fixture.state.config.read().unwrap().clone();
    config.forward_table = forward_table_name("test", "node").unwrap();
    let mut report = NodeHeartbeatRequest::default();
    assert!(reconcile_port_forwards(
        &config,
        &[fixture_forward(false)],
        None,
        &mut report
    ));
    let calls = fixture.read("nft-log");
    assert!(calls.contains(&config.forward_table));
    assert!(!calls.contains("pmman_network_port_forward"));
    assert!(!calls.contains(&forward_table_name("test-2", "node").unwrap()));
    assert!(forward_table_name("test", "custom").is_err());
}

#[test]
fn translated_public_addresses_cannot_overwrite_each_others_dnat() {
    let fixture = KernelFixture::new();
    let config = fixture.state.config.read().unwrap().clone();
    let first = fixture_forward(false);
    let mut second = first.clone();
    second.forward_id = "different-lease".into();
    second.listen_address = "198.51.100.20".into();
    second.target_port = 2211;
    let mut report = NodeHeartbeatRequest::default();
    assert!(reconcile_port_forwards(
        &config,
        &[first.clone(), second.clone()],
        None,
        &mut report
    ));
    assert!(report.applied_port_forwards.is_empty());
    assert_eq!(report.port_forward_errors.len(), 2);
    assert!(report
        .port_forward_errors
        .iter()
        .all(|e| e.error.contains("冲突")));
    assert!(!fixture.read("nft-log").contains("dnat to"));
    let mut restored = NodeHeartbeatRequest::default();
    second.listen_port += 1;
    assert!(reconcile_port_forwards(
        &config,
        &[first, second],
        None,
        &mut restored
    ));
    assert_eq!(restored.applied_port_forwards.len(), 2);
}
