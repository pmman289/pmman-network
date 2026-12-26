use super::*;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;

const JOURNAL: &str = "version.peer-routes.json";

fn restart(f: &KernelFixture, bootstrap: Option<&str>) {
    f.state.config.write().unwrap().route_table = bootstrap.map(str::to_owned);
    f.state.peers.write().unwrap().clear();
    *f.state.authorization.lock().unwrap() = AuthorizationState::default();
    fs::write(f.path.join("ip-log"), "").unwrap();
}

fn snapshot(f: &KernelFixture, table: &str) -> NodeHeartbeatResponse {
    let mut heartbeat = f.heartbeat("live-key");
    heartbeat.route_table = Some(table.into());
    heartbeat
}

fn paths(f: &KernelFixture) -> Vec<Value> {
    let journal: Value = serde_json::from_str(&f.read(JOURNAL)).unwrap();
    journal["paths"].as_array().unwrap().clone()
}

fn aliases(f: &KernelFixture, text: &str) {
    let directory = f.path.join("table-fixture/etc/iproute2/rt_tables.d");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("node.conf"), text).unwrap();
}

#[test]
fn ambiguous_reserved_or_missing_alias_cannot_authorize_a_peer() {
    for mapping in [
        "",
        "254 ospf_return",
        "51820 ospf_return\n51821 ospf_return",
    ] {
        let f = KernelFixture::new();
        aliases(&f, mapping);
        accept_heartbeat(&f.state, &f.relay, snapshot(&f, "ospf_return"));
        assert!(!f.state.authorization.lock().unwrap().report.cleanup_ok);
        assert_eq!(f.read("link-state").trim(), "down");
        assert!(!f.read("ip-log").contains("route replace"));
    }
}

#[test]
fn prior_named_journal_requires_unique_physical_evidence_even_when_the_alias_exists() {
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51821"));
    let mut old: Value = serde_json::from_str(&f.read(JOURNAL)).unwrap();
    for entry in old["paths"].as_array_mut().unwrap() {
        entry["table"] = json!("ospf_return");
    }
    fs::write(f.path.join(JOURNAL), old.to_string()).unwrap();
    aliases(&f, "51820 ospf_return");
    restart(&f, Some("51820"));
    let config = f.state.config.read().unwrap().clone();
    assert!(inventory::RouteJournal::before_quarantine(&config).is_err());
    assert_eq!(f.read(JOURNAL), old.to_string());
    fs::write(
        f.path.join("route-json"),
        json!([
            {"table":"51821","dst":"10.88.0.10","dev":"pmman-test","protocol":"243"},
            {"table":"51821","dst":"fd88:1000::a","dev":"pmman-test","protocol":"243"}
        ])
        .to_string(),
    )
    .unwrap();
    fs::write(
        f.path.join("rule-json"),
        json!([
            {"priority":10000,"src":"all","table":"51821","dst":"10.88.0.10","protocol":"243"},
            {"priority":10000,"src":"all","table":"51821","dst":"fd88:1000::a","protocol":"243"}
        ])
        .to_string(),
    )
    .unwrap();
    inventory::RouteJournal::before_quarantine(&config).unwrap();
    assert_eq!(paths(&f).len(), 2);
    assert!(paths(&f).iter().all(|path| path["table"] == "51821"));
}

#[test]
fn upgrade_rechecks_the_verified_link_even_with_a_valid_prior_journal() {
    for clean_shutdown in [true, false] {
        let f = KernelFixture::new();
        accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51821"));
        if clean_shutdown {
            cleanup_report(&f.state, &f.relay, vec![]).unwrap();
            assert!(paths(&f).is_empty());
            fs::write(
                f.path.join("kernel"),
                "older-key\t10.88.0.11/32 fd88:1000::b/128\n",
            )
            .unwrap();
        }
        let prior = paths(&f);
        restart(&f, Some("51820"));
        // Untagged paths created during rollback. The existing 243 peer
        // (when present) has lost its device routes and keeps only rules.
        fs::write(
            f.path.join("route-json"),
            json!([
                {"table":"51821","dst":"10.88.0.11","dev":"pmman-test"},
                {"table":"51821","dst":"fd88:1000::b","dev":"pmman-test"}
            ])
            .to_string(),
        )
        .unwrap();
        let mut rules = vec![
            json!({"priority":10000,"src":"all","table":"51821","dst":"10.88.0.11"}),
            json!({"priority":10000,"src":"all","table":"51821","dst":"fd88:1000::b"}),
        ];
        for path in &prior {
            rules.push(json!({"priority":10000,"src":"all","table":"51821",
                "protocol":"243","dst":path["host"]}));
        }
        fs::write(f.path.join("rule-json"), json!(rules).to_string()).unwrap();
        let config = f.state.config.read().unwrap().clone();
        for _ in 0..2 {
            inventory::RouteJournal::before_quarantine(&config).unwrap();
            let merged = paths(&f);
            assert_eq!(merged.len(), prior.len() + 2);
            assert!(prior.iter().all(|path| merged.contains(path)));
            for host in ["10.88.0.11", "fd88:1000::b"] {
                assert!(merged.contains(&json!({"table":"51821","host":host,"legacy":true})));
            }
        }
        cleanup_report(&f.state, &f.relay, vec![]).unwrap();
        assert!(paths(&f).is_empty());
        assert!(!f.read("ip-log").contains("table 51820"));
    }
}

#[test]
fn interrupted_revocation_retries_the_original_table_without_a_peer() {
    let table = "51821";
    for (logical, failure) in [("ospf_return", "fail-route"), ("51821", "fail-rule")] {
        let f = KernelFixture::new();
        aliases(&f, "51821 ospf_return # physical ID");
        accept_heartbeat(&f.state, &f.relay, snapshot(&f, logical));
        assert_eq!(
            f.state
                .authorization
                .lock()
                .unwrap()
                .report
                .route_table
                .as_deref(),
            Some(logical)
        );
        assert!(f
            .read("ip-log")
            .contains("table 51821 scope global proto 243"));
        assert!(!f.read("ip-log").contains("table ospf_return"));
        aliases(&f, "51820 ospf_return");
        assert_eq!(paths(&f).len(), 2);
        assert_eq!(
            fs::metadata(f.path.join(JOURNAL))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(!f.read(JOURNAL).contains("test-only"));
        fs::write(f.path.join(failure), "").unwrap();
        assert!(cleanup_report(&f.state, &f.relay, vec!["pending".into()]).is_err());
        assert!(f.read("kernel").is_empty());
        restart(&f, None);
        assert!(cleanup_report(&f.state, &f.relay, vec!["pending".into()]).is_err());
        assert_eq!(f.read("link-state").trim(), "down");
        assert_eq!(paths(&f).len(), 2);
        assert!(paths(&f).iter().all(|p| p["table"] == table));
        let auth = f.state.authorization.lock().unwrap();
        assert!(!auth.report.cleanup_ok && auth.report.released_forward_ids.is_empty());
        drop(auth);
        fs::remove_file(f.path.join(failure)).unwrap();
        let report = cleanup_report(&f.state, &f.relay, vec!["pending".into()]).unwrap();
        assert!(report.cleanup_ok && report.cleanup_only);
        assert_eq!(report.released_forward_ids, ["pending"]);
        assert!(paths(&f).is_empty());
        let log = f.read("ip-log");
        for address in ["10.88.0.10/32", "fd88:1000::a/128"] {
            assert!(log.contains(&format!(
                "rule del priority 10000 to {address} table {table} protocol 243"
            )));
            assert!(log.contains(&format!(
                "route del {address} dev pmman-test table {table} proto 243"
            )));
        }
        assert!(!log.contains("table 51820") && !log.contains("flush"));
    }
}

#[test]
fn interrupted_install_compensation_survives_restart_and_table_migration() {
    let f = KernelFixture::new();
    fs::write(f.path.join("kernel"), "").unwrap();
    fs::write(f.path.join("fail-install"), "").unwrap();
    fs::write(f.path.join("fail-rule"), "").unwrap();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51821"));
    assert!(f.read("kernel").is_empty());
    assert!(f.read("ip-log").contains("-6 rule add priority 10000"));
    assert!(!f.state.authorization.lock().unwrap().report.cleanup_ok);
    fs::remove_file(f.path.join("fail-install")).unwrap();
    restart(&f, Some("51820"));
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51820"));
    assert_eq!(f.read("link-state").trim(), "down");
    assert!(!f.read("ip-log").contains("route replace"));
    assert!(paths(&f).iter().all(|p| p["table"] == "51821"));
    fs::remove_file(f.path.join("fail-rule")).unwrap();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51820"));
    let log = f.read("ip-log");
    assert!(
        log.rfind("table 51821 proto 243").unwrap() < log.find("table 51820 scope global").unwrap()
    );
    assert_eq!(paths(&f).len(), 2);
    assert!(paths(&f).iter().all(|p| p["table"] == "51820"));
    assert!(f.state.authorization.lock().unwrap().report.cleanup_ok);
}

#[test]
fn retained_key_with_new_hosts_drains_previous_addresses_after_restart() {
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51821"));
    restart(&f, Some("51820"));
    let mut next = snapshot(&f, "51821");
    next.active[0].ipv4 = "10.88.0.11/32".into();
    next.active[0].ipv6 = "fd88:1000::b/128".into();
    accept_heartbeat(&f.state, &f.relay, next);
    let log = f.read("ip-log");
    assert!(log.contains("-4 rule del priority 10000 to 10.88.0.10/32 table 51821 protocol 243"));
    assert!(log.contains("-6 route del fd88:1000::a/128 dev pmman-test table 51821 proto 243"));
    assert!(log.contains("-4 route replace 10.88.0.11/32 dev pmman-test table 51821"));
    assert_eq!(paths(&f).len(), 2);
    assert!(paths(&f)
        .iter()
        .all(|p| p["host"] == "10.88.0.11" || p["host"] == "fd88:1000::b"));
}

#[test]
fn malformed_or_foreign_journal_never_grants_or_deletes() {
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51821"));
    let saved: Value = serde_json::from_str(&f.read(JOURNAL)).unwrap();
    for key in [
        "node",
        "interface",
        "public_key_sha256",
        "version",
        "table",
        "host",
        "invalid",
    ] {
        let mut journal = saved.clone();
        match key {
            "table" => journal["paths"][0]["table"] = json!("main"),
            "host" => journal["paths"][0]["host"] = json!("0.0.0.0/0"),
            "invalid" => journal = json!(null),
            _ => journal[key] = json!("foreign"),
        }
        restart(&f, Some("51820"));
        fs::write(f.path.join(JOURNAL), journal.to_string()).unwrap();
        assert!(
            inventory::RouteJournal::before_quarantine(&f.state.config.read().unwrap()).is_err()
        );
        accept_heartbeat(&f.state, &f.relay, f.heartbeat("next-key"));
        assert!(!f.state.authorization.lock().unwrap().report.cleanup_ok);
        assert_eq!(f.read("link-state").trim(), "down");
        assert!(!f.read("ip-log").contains("route del"));
        assert!(!f.read("ip-log").contains("rule del"));
        assert!(!f.read("kernel").contains("next-key"));
        assert!(cleanup_report(&f.state, &f.relay, vec![]).is_err());
        assert_eq!(f.read(JOURNAL), journal.to_string());
    }
}

#[test]
fn unreadable_inventory_after_key_removal_does_not_clear_pending_ownership() {
    let f = KernelFixture::new();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51821"));
    let journal = f.read(JOURNAL);
    fs::write(f.path.join("fail-inventory"), "").unwrap();
    assert!(cleanup_report(&f.state, &f.relay, vec![]).is_err());
    assert!(f.read("kernel").is_empty());
    restart(&f, Some("51820"));
    assert!(cleanup_report(&f.state, &f.relay, vec![]).is_err());
    assert_eq!(f.read("link-state").trim(), "down");
    assert_eq!(f.read(JOURNAL), journal);
    assert!(!f.read("ip-log").contains("rule del"));
    fs::remove_file(f.path.join("fail-inventory")).unwrap();
    assert!(
        cleanup_report(&f.state, &f.relay, vec![])
            .unwrap()
            .cleanup_ok
    );
    assert!(paths(&f).is_empty());
}

#[test]
fn overlapping_foreign_routes_and_legacy_rule_selectors_are_preserved() {
    let f = KernelFixture::new();
    fs::write(
        f.path.join("rule-json"),
        json!([
            {"priority":10000, "src":"all", "dst":"10.88.0.10", "table":"51820", "fwmark":"0xc"},
            {"priority":10000, "src":"all", "dst":"10.88.0.10", "table":"51820"}
        ])
        .to_string(),
    )
    .unwrap();
    assert!(cleanup_report(&f.state, &f.relay, vec![]).is_err());
    assert!(!f.read("ip-log").contains("-4 rule del"));
    fs::write(f.path.join("rule-json"), "[]").unwrap();
    fs::write(
        f.path.join("route-json"),
        json!([
            {"dst":"10.88.0.10","dev":"other-wg","protocol":"12"}
        ])
        .to_string(),
    )
    .unwrap();
    accept_heartbeat(&f.state, &f.relay, snapshot(&f, "51820"));
    assert!(!f.state.authorization.lock().unwrap().report.cleanup_ok);
    assert!(!f.read("ip-log").contains("route replace"));
    assert!(!f.read("ip-log").contains("dev other-wg"));
    assert_eq!(f.read("link-state").trim(), "down");
}

#[test]
#[ignore = "requires disposable Linux network namespace; scripts/verify-port-forward-routing.py"]
fn real_peer_recovery() {
    assert_eq!(env::var("PMMAN_PF_KERNEL_FIXTURE").as_deref(), Ok("1"));
    let f = KernelFixture::new();
    let stage = env::var("PMMAN_PEER_STAGE").unwrap();
    let state = env::var("PMMAN_PF_KERNEL_STATE").unwrap();
    let key = env::var("PMMAN_PEER_PUBLIC_KEY").unwrap();
    {
        let mut config = f.state.config.write().unwrap();
        config.version_path.clone_from(&state);
        config.private_key_path = format!("{state}.key");
        config.server_public_key = ensure_private_key("wg", &config.private_key_path).unwrap();
        config.ip_binary = env::var("PMMAN_PEER_IP").unwrap_or_else(|_| "ip".into());
        config.wg_binary = env::var("PMMAN_PEER_WG").unwrap_or_else(|_| "wg".into());
        config.nft_binary = "nft".into();
        ensure_wireguard_interface(&config).unwrap();
    }
    if stage == "capture" {
        return;
    }
    if stage == "offline" {
        assert!(
            cleanup_report(&f.state, &f.relay, Vec::new())
                .unwrap()
                .cleanup_ok
        );
        return;
    }
    if stage == "migrate" {
        accept_heartbeat(&f.state, &f.relay, f.heartbeat(&key));
        assert!(f.state.authorization.lock().unwrap().report.cleanup_ok);
    }
    let mut next = f.heartbeat(&key);
    next.route_table = Some(
        if stage == "named" {
            "ospf_return"
        } else {
            "51821"
        }
        .into(),
    );
    accept_heartbeat(&f.state, &f.relay, next);
    assert!(f.state.authorization.lock().unwrap().report.cleanup_ok);
    if stage == "revoke" {
        let mut revoked = f.heartbeat(&key);
        revoked.active.clear();
        accept_heartbeat(&f.state, &f.relay, revoked);
        panic!("expected termination after WireGuard peer removal");
    }
}
