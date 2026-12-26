//! Regressions for gateway ownership, durable withdrawals and node recovery.
use super::*;

fn node_request(path: &str, data: Value) -> Request<Body> {
    let mut req = request("POST", path, "", data);
    req.headers_mut()
        .insert("x-pmman-node-token", "node-secret".parse().unwrap());
    req
}

fn registration(network: Value) -> Request<Body> {
    registration_version(network, 0)
}

fn registration_version(network: Value, version: u8) -> Request<Body> {
    let mut body = json!({
        "node_id":"node-a", "name":"A", "wireguard_endpoint":"a.example:21001",
        "probe_endpoint":"a.example:21002", "server_public_key":STANDARD.encode([42u8;32]),
        "network":network
    });
    if version != 0 {
        body["gateway_protocol"] = json!(version);
        body["wireguard_interface"] = json!("pmman-test");
    }
    node_request("/v1/nodes/register", body)
}

#[path = "gateway_transition_tests.rs"]
mod gateway_transition;

fn heartbeat(data: Value) -> Request<Body> {
    node_request("/v1/nodes/node-a/heartbeat", data)
}

fn enrollment(network: &Value) -> Request<Body> {
    request(
        "POST",
        "/v1/admin/nodes",
        "admin",
        json!({"node_id":"other","name":"New","network":network}),
    )
}

fn settings(network: &Value) -> Request<Body> {
    request(
        "POST",
        "/v1/admin/nodes/node-a",
        "admin",
        json!({"enabled":true,"name":"Updated","network":network}),
    )
}

#[tokio::test]
async fn cleanup_only_heartbeat_acknowledges_forwards_without_announcing_availability() {
    let state = fixture();
    let router = app(state.clone());
    let store = &state.port_forward_store;
    let e = entry("cleanup", 23700);
    store.save_entry(&e).unwrap();
    store.save_policy("u1", &policy(&["cleanup"])).unwrap();
    let allocation = store
        .allocate(
            "u1",
            "u1",
            Uuid::new_v4(),
            &e,
            &[Tcp],
            "10.88.0.10:80".parse().unwrap(),
        )
        .unwrap();
    let id = allocation.forward_id;
    store.set_state(&id, "releasing", None, None).unwrap();
    {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("node-a").unwrap();
        node.registered = true;
        node.enabled = false;
        node.route_table = Some("51884".into());
        node.port_forward_snat_ipv4 = Some("192.0.2.10".into());
    }
    let response = router.clone().oneshot(heartbeat(json!({}))).await.unwrap();
    let reply = json_body(response).await;
    assert_eq!(reply["cleanup_only"], true);
    assert_eq!(reply["revoked_forward_ids"], json!([id]));
    assert!(reply["route_table"].is_null());
    assert!(reply["port_forward_snat_ipv4"].is_null());
    // The admin re-enables the node before its cleanup ACK arrives.
    state
        .nodes
        .write()
        .unwrap()
        .get_mut("node-a")
        .unwrap()
        .enabled = true;
    for invalid in [
        json!({"cleanup_only":true,"released_forward_ids":[id]}),
        json!({"cleanup_only":true,"cleanup_ok":true,"released_forward_ids":[id],
            "applied":[{"device_id":Uuid::new_v4(),"public_key":"stale","config_version":1}]}),
    ] {
        let response = router.clone().oneshot(heartbeat(invalid)).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(store.active_count("u1").unwrap(), 1);
    }
    let response = router
        .clone()
        .oneshot(heartbeat(json!({
            "cleanup_only":true, "cleanup_ok":true, "released_forward_ids":[id],
            "network":{"dns_servers":[],"gateway_ipv4":"10.99.0.1/24"}
        })))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let reply = json_body(response).await;
    assert_eq!(reply["cleanup_only"], true);
    for field in [
        "active",
        "port_forwards",
        "relay_peers",
        "revoked_forward_ids",
    ] {
        assert_eq!(reply[field], json!([]));
    }
    assert_eq!(store.active_count("u1").unwrap(), 0);
    {
        let nodes = state.nodes.read().unwrap();
        let node = &nodes["node-a"];
        assert!(node.cleanup_ok);
        assert!(!node_is_healthy(node));
        assert!(node.network.gateway_ipv4.is_none());
    }
    assert_eq!(
        router
            .clone()
            .oneshot(registration(json!({"dns_servers":[]})))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        router.oneshot(heartbeat(json!({}))).await.unwrap().status(),
        StatusCode::OK
    );
    assert!(node_is_connectable(&state.nodes.read().unwrap()["node-a"]));
}

#[tokio::test]
async fn new_gateway_respects_mixed_policies_quarantine_and_equivalent_old_addresses() {
    let state = fixture();
    address_pools::initialize(&state).unwrap();
    let router = app(state.clone());
    for (who, ipv4, ipv6) in [
        (
            "u1",
            json!({"mode":"manual","address":"192.0.2.71"}),
            json!({"mode":"automatic"}),
        ),
        (
            "admin",
            json!({"mode":"automatic"}),
            json!({"mode":"pool_fixed","address":"fd88:1000::71"}),
        ),
    ] {
        let revision = state
            .address_pools
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .revision;
        let req = request(
            "POST",
            &format!("/v1/admin/users/{who}/address-policy"),
            "admin",
            json!({"revision":revision,"ipv4":ipv4,"ipv6":ipv6}),
        );
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(state.users.read().unwrap()[who].address_mode, "automatic");
    }
    let mut revoked = legacy_device();
    revoked.status = "revoked".into();
    revoked.user_id = "deleted-account".into();
    let revoked_id = revoked.device_id;
    state.devices.write().unwrap().insert(revoked_id, revoked);
    state.orphan_targets.write().unwrap().insert(
        "old-rule".into(),
        ("node-a".into(), "203.0.113.19".parse().unwrap()),
    );
    {
        let mut users = state.users.write().unwrap();
        let user = users.get_mut("u1").unwrap();
        user.leased_ipv4 = Some("10.88.0.21".into());
        user.leased_ipv6 = Some("fd88:1000::21".into());
    }
    assert_eq!(
        router
            .clone()
            .oneshot(registration(json!({"dns_servers":[]})))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let previous = serde_json::to_value(&*state.nodes.read().unwrap()).unwrap();
    for network in [
        json!({"dns_servers":[],"gateway_ipv4":"192.0.2.71/24"}),
        json!({"dns_servers":[],"gateway_ipv6":"fd88:1000:0:0:0:0:0:71/64"}),
        json!({"dns_servers":[],"gateway_ipv4":"10.88.0.21/24"}),
        json!({"dns_servers":[],"gateway_ipv6":"fd88:1000::21/64"}),
        json!({"dns_servers":[],"gateway_ipv4":"10.88.0.10/24"}),
        json!({"dns_servers":[],"gateway_ipv6":"fd88:1000::a/64"}),
        json!({"dns_servers":[],"gateway_ipv4":"203.0.113.19/32"}),
    ] {
        for req in [
            enrollment(&network),
            settings(&network),
            registration(network.clone()),
            heartbeat(json!({"network":network})),
        ] {
            let response = router.clone().oneshot(req).await.unwrap();
            assert_eq!(response.status(), StatusCode::CONFLICT, "{network}");
        }
        assert_eq!(
            serde_json::to_value(&*state.nodes.read().unwrap()).unwrap(),
            previous
        );
    }
    // Do not prevent a historical node from reporting the same IP, even if
    // it predates conflict detection. Changing the other family still checks it.
    state
        .nodes
        .write()
        .unwrap()
        .get_mut("node-a")
        .unwrap()
        .network
        .gateway_ipv6 = Some("fd88:1000::71/64".into());
    let same = json!({"dns_servers":[],"gateway_ipv6":"fd88:1000:0:0:0:0:0:71/96"});
    assert_eq!(
        router
            .clone()
            .oneshot(heartbeat(json!({"network":same})))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let mut conflict = same.clone();
    conflict["gateway_ipv4"] = json!("10.88.0.10/24");
    assert_eq!(
        router
            .clone()
            .oneshot(settings(&conflict))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    state
        .devices
        .write()
        .unwrap()
        .get_mut(&revoked_id)
        .unwrap()
        .status = "released".into();
    assert_eq!(
        router.oneshot(settings(&conflict)).await.unwrap().status(),
        StatusCode::OK
    );
}

#[test]
fn concurrent_reservation_and_gateway_publication_have_exactly_one_winner() {
    let state = fixture();
    address_pools::initialize(&state).unwrap();
    let start = std::sync::Barrier::new(2);
    let (reserve, enroll) = std::thread::scope(|scope| {
        let reserve = scope.spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            start.wait();
            runtime.block_on(request_for_orphan_target(&state))
        });
        let network = json!({"dns_servers":[],"gateway_ipv4":"10.88.0.10/24"});
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        start.wait();
        let enroll = runtime
            .block_on(app(state.clone()).oneshot(enrollment(&network)))
            .unwrap()
            .status();
        (reserve.join().unwrap(), enroll)
    });
    assert!(matches!(
        (reserve, enroll),
        (StatusCode::OK, StatusCode::CONFLICT) | (StatusCode::CONFLICT, StatusCode::OK)
    ));
}

fn pg_fixture(db: &TestDatabase) -> AppState {
    let mut state = fixture();
    let database = Arc::new(db::PgStore::connect(&db.url).unwrap());
    state.port_forward_store = port_forward::PortForwardStore::from_database(&database);
    state.database = Some(database);
    state
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_self_reported_gateways_survive_restart_and_failed_writes_roll_back() {
    let db = TestDatabase::new();
    let state = pg_fixture(&db);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let send = |req: Request<Body>| {
        runtime
            .block_on(app(state.clone()).oneshot(req))
            .unwrap()
            .status()
    };
    persist_users(&state, &state.users.read().unwrap()).unwrap();
    address_pools::initialize(&state).unwrap();
    let old = json!({"dns_servers":[],"gateway_ipv4":"10.88.0.1/24"});
    let changed = json!({"dns_servers":[],"gateway_ipv4":"10.88.0.10/24"});
    assert_eq!(send(registration_version(old.clone(), 1)), StatusCode::OK);
    let mut client = db.client();
    client
        .batch_execute(
            "CREATE FUNCTION reject_gateway() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN RAISE EXCEPTION 'injected'; END$$;
        CREATE TRIGGER reject_gateway BEFORE INSERT OR UPDATE ON pmman_documents
        FOR EACH ROW WHEN (NEW.document_key='nodes') EXECUTE FUNCTION reject_gateway()",
        )
        .unwrap();
    assert_eq!(send(heartbeat(json!({"network":old}))), StatusCode::OK);
    assert_eq!(
        send(heartbeat(json!({"network":changed}))),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        state.nodes.read().unwrap()["node-a"]
            .network
            .gateway_ipv4
            .as_deref(),
        Some("10.88.0.1/24")
    );
    client
        .batch_execute("DROP TRIGGER reject_gateway ON pmman_documents")
        .unwrap();
    assert_eq!(send(heartbeat(json!({"network":changed}))), StatusCode::OK);
    load_node_registry(&state).unwrap();
    assert_eq!(
        state.nodes.read().unwrap()["node-a"]
            .network
            .gateway_ipv4
            .as_deref(),
        Some("10.88.0.10/24")
    );
    assert_eq!(
        runtime.block_on(request_for_orphan_target(&state)),
        StatusCode::CONFLICT
    );
    let moved = json!({"dns_servers":[],"gateway_ipv4":"10.88.0.11/24"});
    assert_eq!(send(settings(&moved)), StatusCode::OK);
    let current = || {
        state.nodes.read().unwrap()["node-a"]
            .gateway_transition
            .as_ref()
            .map(|change| change.id)
    };
    let id = current().unwrap();
    let ack = || heartbeat(json!({"cleanup_ok":true,"applied_gateway_transition":id}));
    client
        .batch_execute(
            "CREATE TRIGGER reject_gateway BEFORE INSERT OR UPDATE ON pmman_documents
             FOR EACH ROW WHEN (NEW.document_key='nodes') EXECUTE FUNCTION reject_gateway()",
        )
        .unwrap();
    assert_eq!(send(ack()), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(current(), Some(id));
    assert_eq!(
        runtime.block_on(request_for_orphan_target(&state)),
        StatusCode::CONFLICT
    );
    client
        .batch_execute("DROP TRIGGER reject_gateway ON pmman_documents")
        .unwrap();
    load_node_registry(&state).unwrap();
    assert_eq!(current(), Some(id));
    assert_eq!(send(ack()), StatusCode::OK);
    load_node_registry(&state).unwrap();
    assert!(current().is_none());
    assert_eq!(
        runtime.block_on(request_for_orphan_target(&state)),
        StatusCode::OK
    );
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_invalid_node_dns_and_gateway_changes_never_publish() {
    let db = TestDatabase::new();
    let state = pg_fixture(&db);
    let database = state.database.as_ref().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    persist_users(&state, &state.users.read().unwrap()).unwrap();
    address_pools::initialize(&state).unwrap();
    let send = |req: Request<Body>| {
        runtime
            .block_on(app(state.clone()).oneshot(req))
            .unwrap()
            .status()
    };
    let valid = json!({
        "dns_servers":["10.88.0.1"], "gateway_ipv4":"10.88.0.1/24",
        "pmmandns_domestic_upstreams":["192.0.2.53"],
        "pmmandns_foreign_upstreams":["198.51.100.53:53"],
        "pmmandns_rules":[{"suffix":"service.example","upstreams":["198.51.100.53"]}]
    });
    assert_eq!(send(registration(valid.clone())), StatusCode::OK);
    assert_eq!(
        runtime.block_on(request_for_orphan_target(&state)),
        StatusCode::OK
    );
    let before = database.get_document("nodes").unwrap().unwrap();
    let previous = serde_json::to_value(&*state.nodes.read().unwrap()).unwrap();
    let mut invalid_rule = valid.clone();
    invalid_rule["pmmandns_rules"][0]["upstreams"] = json!(["203.0.113.53"]);
    let mut self_reference = valid.clone();
    self_reference["pmmandns_domestic_upstreams"] = json!(["10.88.0.1:5353"]);
    let mut mapped = valid.clone();
    mapped["pmmandns_domestic_upstreams"] = json!(["[::ffff:10.88.0.1]:5353"]);
    let occupied = json!({"dns_servers":[],"gateway_ipv4":"10.88.0.10/32"});
    for (bad, expected) in [
        (invalid_rule.clone(), StatusCode::BAD_REQUEST),
        (self_reference, StatusCode::BAD_REQUEST),
        (mapped, StatusCode::BAD_REQUEST),
        (occupied, StatusCode::CONFLICT),
    ] {
        for req in [
            settings(&bad),
            enrollment(&bad),
            registration(bad.clone()),
            heartbeat(json!({"network":bad})),
        ] {
            assert_eq!(send(req), expected);
        }
        assert_eq!(
            database.get_document("nodes").unwrap().as_deref(),
            Some(before.as_str())
        );
        assert_eq!(
            serde_json::to_value(&*state.nodes.read().unwrap()).unwrap(),
            previous
        );
    }
    assert_eq!(send(settings(&valid)), StatusCode::OK);
    // Once managed by an operator, stale local DNS cannot replace the desired
    // settings or prevent a restarted node from receiving its new policy.
    assert_eq!(send(registration(invalid_rule.clone())), StatusCode::OK);
    assert_eq!(
        send(heartbeat(json!({"network":invalid_rule}))),
        StatusCode::OK
    );
    let stored: HashMap<String, Node> =
        serde_json::from_str(&database.get_document("nodes").unwrap().unwrap()).unwrap();
    let policy = node_network(&stored["node-a"]);
    assert_eq!(
        policy.pmmandns_rules[0].upstreams,
        policy.pmmandns_foreign_upstreams
    );
    assert!(pmman_protocol::dns::node_policy(&policy).unwrap().is_some());
}

#[test]
fn stale_gateway_withdrawal_protects_a_reauthorized_key_and_retries_only_failures() {
    let mut state = fixture();
    state.gateway.interface = Some("pmman-test".into());
    let active = legacy_device();
    let mut duplicate = legacy_device();
    duplicate.status = "revoked".into();
    duplicate.user_id = "old-owner".into();
    let mut pending = legacy_device();
    pending.status = "revoked".into();
    pending.public_key = STANDARD.encode([11u8; 32]);
    let mut successful = pending.clone();
    successful.device_id = Uuid::new_v4();
    successful.public_key = STANDARD.encode([12u8; 32]);
    let mut devices: HashMap<_, _> = [active.clone(), duplicate, pending.clone(), successful]
        .into_iter()
        .map(|d| (d.device_id, d))
        .collect();
    let mut attempts = Vec::new();
    assert!(
        lifecycle::reconcile_gateway_with(&state, &mut devices, None, |interface, key| {
            assert_eq!(interface, "pmman-test");
            assert_ne!(key, active.public_key);
            attempts.push(key.to_owned());
            if key == pending.public_key {
                Err("injected".into())
            } else {
                Ok(())
            }
        })
        .is_err()
    );
    assert_eq!(attempts.len(), 2);
    lifecycle::reconcile_gateway_with(&state, &mut devices, None, |_, key| {
        assert_eq!(key, pending.public_key);
        attempts.push(key.to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(attempts.len(), 3);
    assert_eq!(devices[&active.device_id].status, "active");
    assert_eq!(devices[&pending.device_id].status, "revoked");
    lifecycle::reconcile_gateway_with(&state, &mut devices, None, |_, _| {
        panic!("duplicate removal")
    })
    .unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_local_peer_recovery_retries_without_releasing_or_removing_a_new_generation() {
    use std::os::unix::fs::PermissionsExt;
    let db = TestDatabase::new();
    let mut state = pg_fixture(&db);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = env::temp_dir().join(format!("pmman-gateway-{}", Uuid::new_v4()));
    fs::create_dir(&temp).unwrap();
    let command = temp.join("fake-wg");
    fs::write(&command, r#"#!/bin/sh
set -eu
dir=$(dirname "$0")
printf '%s\n' "$2" >> "$dir/calls"
[ "$1" = set ] && [ "$2" = pmman-test ] && [ "$3" = peer ] && [ "$4" = "$(cat "$dir/expected")" ] || exit 2
case "$5" in
  allowed-ips) printf active > "$dir/kernel" ;;
  remove)
    [ ! -f "$dir/fail" ] || exit 3
    printf removed > "$dir/kernel"
    ;;
  *) exit 4 ;;
esac
"#).unwrap();
    fs::set_permissions(&command, fs::Permissions::from_mode(0o700)).unwrap();
    state.gateway.interface = Some("pmman-test".into());
    state.gateway.wg_binary = command.to_string_lossy().into_owned();
    state.gateway.server_public_key = STANDARD.encode([42u8; 32]);
    // Simulate a pre-upgrade document with no interface metadata and a
    // surviving kernel peer. Physical nodes named legacy stay out of scope.
    let original = legacy_device();
    let id = original.device_id;
    let key = original.public_key.clone();
    fs::write(temp.join("expected"), &key).unwrap();
    fs::write(temp.join("kernel"), "active").unwrap();
    let kernel = || fs::read_to_string(temp.join("kernel")).unwrap();
    let calls = || {
        fs::read_to_string(temp.join("calls"))
            .unwrap()
            .lines()
            .count()
    };
    let mut physical = legacy_device();
    physical.user_id = "admin".into();
    physical.username = "admin".into();
    physical.ipv4 = "10.88.0.11".into();
    physical.ipv6 = "fd88:1000::b".into();
    physical.entry_id = Some("legacy-default".into());
    physical.public_key = STANDARD.encode([43u8; 32]);
    let mut released = legacy_device();
    released.user_id = "deleted".into();
    released.status = "released".into();
    released.public_key = STANDARD.encode([44u8; 32]);
    {
        let mut users = state.users.write().unwrap();
        let user = users.get_mut("u1").unwrap();
        user.leased_ipv4 = Some(original.ipv4.clone());
        user.leased_ipv6 = Some(original.ipv6.clone());
        persist_users(&state, &users).unwrap();
    }
    let history = [original, physical, released]
        .into_iter()
        .map(|d| (d.device_id, d))
        .collect();
    persist_devices(&state, &history).unwrap();
    load_device_registry(&state).unwrap();
    address_pools::initialize(&state).unwrap();
    assert_eq!(kernel(), "removed");
    assert_eq!(calls(), 1);
    assert_eq!(state.devices.read().unwrap()[&id].status, "revoked");
    load_device_registry(&state).unwrap();
    user_deletion::retry_legacy_cleanup(&state).unwrap();
    assert_eq!(calls(), 1);
    let send = |state: &AppState, path: &str, user: &str, body: Value| {
        runtime
            .block_on(app(state.clone()).oneshot(request("POST", path, user, body)))
            .unwrap()
            .status()
    };
    let reconnect = |state: &AppState| {
        assert_eq!(
            send(
                state,
                "/v1/devices/register",
                "u1",
                json!({"public_key":key})
            ),
            StatusCode::OK
        );
        let devices = state.devices.read().unwrap();
        let device = &devices[&id];
        assert_eq!(device.status, "active");
        assert_eq!(device.ipv4, "10.88.0.10");
        assert_eq!(device.ipv6, "fd88:1000::a");
        assert_eq!(kernel(), "active");
    };
    reconnect(&state);
    expire_client_leases(&state, Utc::now() + Duration::hours(1)).unwrap();
    assert_eq!(
        send(
            &state,
            &format!("/v1/devices/{id}/heartbeat"),
            "u1",
            json!({})
        ),
        StatusCode::NO_CONTENT
    );
    fs::write(temp.join("fail"), "").unwrap();
    assert_eq!(
        send(
            &state,
            &format!("/v1/devices/{id}/revoke"),
            "u1",
            json!({"public_key":key})
        ),
        StatusCode::BAD_GATEWAY
    );
    assert_eq!(kernel(), "active");
    assert_eq!(state.devices.read().unwrap()[&id].status, "revoked");
    assert_eq!(
        send(
            &state,
            "/v1/devices/register",
            "u1",
            json!({"public_key":STANDARD.encode([54u8;32])})
        ),
        StatusCode::CONFLICT
    );
    assert_eq!(state.devices.read().unwrap()[&id].public_key, key);
    fs::remove_file(temp.join("fail")).unwrap();
    user_deletion::retry_legacy_cleanup(&state).unwrap();
    assert_eq!(kernel(), "removed");
    assert_eq!(state.devices.read().unwrap()[&id].status, "revoked");
    let live: i64 = db
        .client()
        .query_one(
            "SELECT count(*) FROM address_leases WHERE user_id='u1' AND state='allocated'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(live, 2);
    reconnect(&state);
    fs::write(temp.join("fail"), "").unwrap();
    assert_eq!(
        send(
            &state,
            &format!("/v1/admin/devices/{id}/revoke"),
            "admin",
            json!({})
        ),
        StatusCode::BAD_GATEWAY
    );
    reconnect(&state);
    fs::remove_file(temp.join("fail")).unwrap();
    let before = calls();
    assert_eq!(
        lifecycle::cleanup_gateway(&state, &[id]),
        StatusCode::NO_CONTENT
    );
    user_deletion::retry_legacy_cleanup(&state).unwrap();
    assert_eq!(calls(), before);
    assert_eq!(kernel(), "active");
    // A changed service environment must never target another interface,
    // nor silently discard the original pending withdrawal on restart.
    state.gateway.interface = Some("other".into());
    load_device_registry(&state).unwrap();
    assert!(user_deletion::retry_legacy_cleanup(&state).is_err());
    assert_eq!(calls(), before);
    state.gateway.interface = Some("pmman-test".into());
    user_deletion::retry_legacy_cleanup(&state).unwrap();
    assert_eq!(kernel(), "removed");
    assert_eq!(calls(), before + 1);
    fs::remove_dir_all(temp).unwrap();
}
