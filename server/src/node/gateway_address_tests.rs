//! Dedicated mock link plus the real authorization and report machinery.
use super::*;

fn snapshot(f: &KernelFixture, id: Uuid) -> NodeHeartbeatResponse {
    let mut h = f.heartbeat("current-key");
    h.network.gateway_ipv4 = Some("10.88.0.12/24".into());
    h.network.gateway_ipv6 = Some("fd88:1000::12/64".into());
    h.network.dns_servers = vec!["192.0.2.53".into()];
    h.gateway_transition = Some(GatewayTransition {
        id,
        retiring: ["10.88.0.10", "10.88.0.11", "fd88:1000::10"]
            .into_iter()
            .map(|ip| ip.parse().unwrap())
            .collect(),
    });
    h
}

fn ack(f: &KernelFixture) -> Option<Uuid> {
    f.state
        .authorization
        .lock()
        .unwrap()
        .report
        .applied_gateway_transition
}

#[test]
fn restart_does_not_install_bootstrap_and_recovers_multiple_partial_gateway_changes() {
    let f = KernelFixture::new();
    let config = initial_runtime_config(&f.state.config.read().unwrap());
    ensure_wireguard_interface(&config).unwrap();
    *f.state.config.write().unwrap() = config;
    expire_authorization(&f.state, &f.relay, Instant::now());
    assert!(!f.read("ip-log").contains("address replace"));
    fs::write(
        f.path.join("addresses"),
        "10.88.0.10/24\n10.88.0.11/29\nfd88:1000::10/96\n10.88.0.12/25\n192.0.2.9/32\nfe80::1/64\n",
    )
    .unwrap();
    let id = Uuid::new_v4();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, id));
    assert_eq!(ack(&f), Some(id));
    let actual = f.read("addresses");
    assert_eq!(
        actual,
        "192.0.2.9/32\nfe80::1/64\n10.88.0.12/24\nfd88:1000::12/64\n"
    );
    let log = f.read("ip-log");
    assert!(log.contains("address del 10.88.0.11/29 dev pmman-test"));
    assert!(log.contains("address del fd88:1000::10/96 dev pmman-test"));
    assert!(!log.contains("address del 192.0.2.9"));
    assert!(!log.contains("address del 10.88.0.12/24"));
    // A lost response is safe to retry, even after another process restart.
    let restart = initial_runtime_config(&f.state.config.read().unwrap());
    *f.state.config.write().unwrap() = restart;
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, id));
    assert_eq!(ack(&f), Some(id));
    assert_eq!(f.read("addresses"), actual);
    let clean = cleanup_report(&f.state, &f.relay, vec![]).unwrap();
    assert!(clean.applied_gateway_transition.is_none());
    assert_eq!(ack(&f), None);
}

#[test]
fn address_command_and_inventory_failures_withhold_gateway_ack_and_retry() {
    for fault in [
        "fail-address-list",
        "bad-address-list",
        "fail-address-del",
        "skip-address-del",
        "fail-address-replace",
        "skip-address-replace",
        "fail-nft",
    ] {
        let f = KernelFixture::new();
        fs::write(f.path.join("addresses"), "10.88.0.10/24\n").unwrap();
        let id = Uuid::new_v4();
        fs::write(f.path.join(fault), r#"[{"ifname":"eth0","addr_info":[]}]"#).unwrap();
        accept_heartbeat(&f.state, &f.relay, snapshot(&f, id));
        assert_eq!(ack(&f), None, "{fault}");
        assert_eq!(f.read("link-state").trim(), "down", "{fault}");
        fs::remove_file(f.path.join(fault)).unwrap();
        accept_heartbeat(&f.state, &f.relay, snapshot(&f, id));
        assert_eq!(ack(&f), Some(id), "{fault}");
        assert!(!f.read("addresses").contains("10.88.0.10/"));
    }
}

#[test]
fn prefix_migration_keeps_current_host_and_never_deletes_the_target() {
    let f = KernelFixture::new();
    fs::write(f.path.join("addresses"), "10.88.0.1/24\nfd88:1000::1/64\n").unwrap();
    let mut config = f.state.config.read().unwrap().clone();
    let network = NodeNetworkConfig {
        gateway_ipv4: Some("10.88.0.1/25".into()),
        gateway_ipv6: Some("fd88:1000:0:0:0:0:0:1/64".into()),
        ..Default::default()
    };
    let bad = GatewayTransition {
        id: Uuid::new_v4(),
        retiring: vec!["10.88.0.1".parse().unwrap()],
    };
    assert!(apply_master_gateway_addresses(&mut config, &network, Some(&bad)).is_err());
    assert!(f.read("ip-log").is_empty());
    apply_master_gateway_addresses(&mut config, &network, None).unwrap();
    assert_eq!(f.read("addresses"), "10.88.0.1/25\nfd88:1000::1/64\n");
    assert!(!f.read("ip-log").contains("address del fd88"));
}

#[test]
fn legacy_restart_removes_only_known_bootstrap_hosts_on_the_first_authorized_update() {
    let f = KernelFixture::new();
    let mut runtime = initial_runtime_config(&f.state.config.read().unwrap());
    fs::write(
        f.path.join("addresses"),
        "10.88.0.1/24\nfd88:1000::1/64\n192.0.2.4/32\n",
    )
    .unwrap();
    let desired = NodeNetworkConfig {
        gateway_ipv4: Some("10.90.0.1/24".into()),
        gateway_ipv6: Some("fd90:1000::1/64".into()),
        ..Default::default()
    };
    apply_master_gateway_addresses(&mut runtime, &desired, None).unwrap();
    assert_eq!(
        f.read("addresses"),
        "192.0.2.4/32\n10.90.0.1/24\nfd90:1000::1/64\n"
    );
    assert!(runtime.bootstrap_addresses.is_empty());
}

#[test]
fn do_not_delete_a_primary_if_linux_might_remove_an_unrelated_secondary() {
    let f = KernelFixture::new();
    let mut config = f.state.config.read().unwrap().clone();
    let initial = "10.88.0.1/24\n10.88.0.99/24\nfd88:1000::1/64\n";
    fs::write(f.path.join("addresses"), initial).unwrap();
    let desired = NodeNetworkConfig {
        gateway_ipv4: Some("10.90.0.1/24".into()),
        gateway_ipv6: Some("fd90:1000::1/64".into()),
        ..Default::default()
    };
    let error = apply_master_gateway_addresses(&mut config, &desired, None).unwrap_err();
    assert!(error.contains("shares the retiring"));
    assert!(!f.read("ip-log").contains("address del"));
    assert_eq!(f.read("addresses"), initial);
    assert_eq!(config.ipv4_address.as_deref(), Some("10.88.0.1/24"));
}
