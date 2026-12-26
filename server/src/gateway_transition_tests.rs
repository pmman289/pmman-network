//! Real master routes and persistence with a simulated authenticated node.
use super::*;

fn single(last: u8) -> Value {
    json!({"dns_servers":[], "gateway_ipv4":format!("10.88.0.{last}/24")})
}

fn ack(id: &Value) -> Value {
    json!({"cleanup_ok":true,"applied_gateway_transition":id})
}

async fn send(router: &Router, req: Request<Body>) -> Value {
    let response = router.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await
}

fn connect() -> Request<Body> {
    request(
        "POST",
        "/v1/client/connections",
        "u1",
        json!({"node_id":"node-a","public_key":STANDARD.encode([9u8;32]),"split_route_source":"client_builtin_v1"}),
    )
}

fn access(open: bool) -> Request<Body> {
    request(
        "POST",
        "/v1/admin/nodes/node-a",
        "admin",
        json!({"enabled":true,"connectable":open}),
    )
}

async fn conflict(router: &Router, req: Request<Body>, hint: &str) {
    let response = router.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let detail = json_body(response).await;
    assert!(detail["error"].as_str().unwrap().contains(hint), "{detail}");
}

fn gateway_fixture() -> (AppState, PathBuf) {
    let dir = env::temp_dir().join(format!("pmman-live-gateway-{}", Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let mut state = fixture();
    state.geosite_dir = Some(dir.clone());
    state.node_store = Some(dir.join("nodes.json"));
    let bytes =
        b"\x0a\x0b\x0a\x02cn\x12\x05\x08\x02\x12\x01a\x0a\x0b\x0a\x02us\x12\x05\x08\x02\x12\x01b";
    fs::write(dir.join("geosite.dat"), bytes).unwrap();
    fs::write(
        dir.join("manifest.json"),
        json!({
            "file_name":"geosite.dat","version":"gateway-test","size":bytes.len(),
            "sha256":format!("{:x}",Sha256::digest(bytes)), "domestic":"cn","foreign":"us"
        })
        .to_string(),
    )
    .unwrap();
    address_pools::initialize(&state).unwrap();
    (state, dir)
}

async fn waiting_device(state: &AppState) -> Device {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let found = state
                .devices
                .read()
                .unwrap()
                .values()
                .find(|d| d.status == "active")
                .cloned();
            if let Some(device) = found {
                return device;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("connection never reached kernel installation")
}

fn installed(device: &Device) -> Request<Body> {
    heartbeat(json!({"cleanup_ok":true, "applied":[{
        "device_id":device.device_id,"public_key":device.public_key,"config_version":device.config_version
    }]}))
}

#[tokio::test]
async fn active_and_installing_clients_protect_gateway_hosts_but_receive_fresh_dns() {
    let (state, dir) = gateway_fixture();
    let router = app(state.clone());
    let mut initial = single(21);
    initial["gateway_ipv6"] = json!("fd88:1000::21/64");
    send(&router, registration_version(initial.clone(), 1)).await;
    send(&router, heartbeat(json!({}))).await;
    let attempt = tokio::spawn(router.clone().oneshot(connect()));
    let device = waiting_device(&state).await;
    let persisted = fs::read(dir.join("nodes.json")).unwrap();
    let mut moved = initial.clone();
    moved["gateway_ipv4"] = json!("10.88.0.22/24");
    let mut moved6 = initial.clone();
    moved6["gateway_ipv6"] = json!("fd88:1000::22/64");
    for req in [
        settings(&moved),
        settings(&moved6),
        registration(moved.clone()),
        heartbeat(json!({"network":moved6})),
        request(
            "POST",
            "/v1/admin/nodes/node-a",
            "admin",
            json!({"enabled":true,"connectable":false,"network":moved}),
        ),
    ] {
        conflict(&router, req, "允许客户端连接").await;
    }
    assert_eq!(fs::read(dir.join("nodes.json")).unwrap(), persisted);
    assert!(state.nodes.read().unwrap()["node-a"].connectable);
    assert_eq!(
        state.devices.read().unwrap()[&device.device_id].status,
        "active"
    );
    let mut revised = initial;
    revised["gateway_ipv4"] = json!("10.88.0.21/25");
    revised["gateway_ipv6"] = json!("fd88:1000:0:0:0:0:0:21/96");
    revised["dns_servers"] = json!(["192.0.2.53"]);
    send(&router, settings(&revised)).await;
    send(&router, installed(&device)).await;
    let response = attempt.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let config = json_body(response).await;
    for key in ["gateway_ipv4", "gateway_ipv6", "dns_servers"] {
        assert_eq!(config[key], revised[key]);
    }
    conflict(&router, settings(&moved), "允许客户端连接").await;
    send(&router, access(false)).await;
    assert_eq!(
        state.devices.read().unwrap()[&device.device_id].status,
        "revoked"
    );
    send(&router, settings(&moved)).await;
    let renewal = request(
        "POST",
        &format!("/v1/devices/{}/heartbeat", device.device_id),
        "u1",
        json!({"public_key":device.public_key,"config_version":device.config_version}),
    );
    assert_eq!(
        router.clone().oneshot(renewal).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    conflict(&router, connect(), "迁移").await;
    conflict(&router, access(true), "迁移").await;
    let snapshot = send(&router, heartbeat(json!({}))).await;
    assert_eq!(snapshot["active"], json!([]));
    send(
        &router,
        heartbeat(ack(&snapshot["gateway_transition"]["id"])),
    )
    .await;
    send(&router, access(true)).await;
    let reconnect = tokio::spawn(router.clone().oneshot(connect()));
    let fresh = waiting_device(&state).await;
    assert!(fresh.config_version > device.config_version);
    send(&router, installed(&fresh)).await;
    let response = reconnect.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await["gateway_ipv4"],
        moved["gateway_ipv4"]
    );
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn migration_cannot_publish_an_old_selection_or_release_a_revoked_install() {
    let (state, dir) = gateway_fixture();
    let router = app(state.clone());
    send(&router, registration_version(single(21), 1)).await;
    send(&router, heartbeat(json!({}))).await;
    let (selected, entry) = resolve_client_entry(&state, None, Some("node-a"), true).unwrap();
    let attempt = tokio::spawn(router.clone().oneshot(connect()));
    let device = waiting_device(&state).await;
    send(&router, access(false)).await;
    send(&router, settings(&single(22))).await;
    let snapshot = send(&router, installed(&device)).await;
    assert!(snapshot["active"].as_array().unwrap().is_empty());
    assert!(!attempt.await.unwrap().unwrap().status().is_success());
    send(
        &router,
        heartbeat(ack(&snapshot["gateway_transition"]["id"])),
    )
    .await;
    send(&router, access(true)).await;
    // The initial selection could have been made by another concurrent
    // request immediately before this entire migration and revocation.
    let principal = authenticate(&state, connect().headers()).unwrap();
    let result = register_selected_device(
        &state,
        principal,
        serde_json::from_value(json!({"public_key":STANDARD.encode([8u8;32])})).unwrap(),
        &selected.node_id,
        &selected.gateway,
        false,
        Some((&entry, &selected.network)),
    );
    assert!(matches!(result, Err((StatusCode::CONFLICT, _))));
    assert_eq!(
        state.devices.read().unwrap()[&device.device_id].status,
        "revoked"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn configured_families_cannot_disappear_from_admin_or_self_reports() {
    for network in [
        single(10),
        json!({"dns_servers":[],"gateway_ipv6":"fd88:1000::10/64"}),
    ] {
        let state = fixture();
        let router = app(state.clone());
        let empty = json!({"dns_servers":[]});
        send(&router, registration_version(empty.clone(), 1)).await;
        send(&router, registration_version(network.clone(), 1)).await;
        for req in [
            registration_version(empty.clone(), 1),
            heartbeat(json!({"network":empty})),
            settings(&empty),
        ] {
            let response = router.clone().oneshot(req).await.unwrap();
            assert_eq!(response.status(), StatusCode::CONFLICT);
        }
        let mut dual = single(10);
        dual["gateway_ipv6"] = json!("fd88:1000::10/64");
        let result = send(&router, settings(&dual)).await;
        assert!(result.get("pendingGatewayAddresses").is_none());
        let response = router.clone().oneshot(settings(&network)).await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert!(json_body(response).await["error"]
            .as_str()
            .unwrap()
            .contains("迁移"));
        let snapshot = send(&router, heartbeat(json!({}))).await;
        for field in ["gateway_ipv4", "gateway_ipv6"] {
            assert_eq!(snapshot["network"][field], dual[field]);
        }
    }
}

#[tokio::test]
async fn multiple_changes_survive_restart_and_only_the_current_active_ack_releases() {
    let dir = env::temp_dir().join(format!("pmman-gateway-transition-{}", Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let mut state = fixture();
    state.node_store = Some(dir.join("nodes.json"));
    address_pools::initialize(&state).unwrap();
    let router = app(state.clone());
    send(&router, registration_version(single(10), 1)).await;
    let summary = send(&router, settings(&single(11))).await;
    assert_eq!(summary["pendingGatewayAddresses"], json!(["10.88.0.10"]));
    let first = send(&router, heartbeat(json!({}))).await;
    let stale = &first["gateway_transition"]["id"];
    assert!(stale.is_string());
    send(&router, settings(&single(12))).await;
    load_node_registry(&state).unwrap();
    let snapshot = send(&router, heartbeat(ack(stale))).await;
    let current = &snapshot["gateway_transition"]["id"];
    assert!(current.is_string() && current != stale);
    let pending = json!(["10.88.0.10", "10.88.0.11"]);
    assert_eq!(snapshot["gateway_transition"]["retiring"], pending);
    for report in [
        json!({"cleanup_ok":true}),
        json!({"cleanup_ok":false,"applied_gateway_transition":current}),
        json!({"cleanup_ok":true,"cleanup_only":true,"applied_gateway_transition":current}),
        json!({"cleanup_ok":true,"applied_gateway_transition":current,
            "errors":[{"device_id":Uuid::new_v4(),"public_key":"key","config_version":1,"error":"pending"}]}),
    ] {
        send(&router, heartbeat(report)).await;
        assert_eq!(
            request_for_orphan_target(&state).await,
            StatusCode::CONFLICT
        );
    }
    let toggle = |enabled| {
        request(
            "POST",
            "/v1/admin/nodes/node-a",
            "admin",
            json!({"enabled":enabled}),
        )
    };
    send(&router, toggle(false)).await;
    let disabled = send(&router, heartbeat(ack(current))).await;
    assert!(disabled.get("gateway_transition").is_none());
    assert_eq!(disabled["cleanup_only"], true);
    send(&router, toggle(true)).await;
    let enabled = send(&router, heartbeat(ack(current))).await;
    assert_eq!(enabled["gateway_transition"]["retiring"], pending);
    let before = &enabled["gateway_transition"]["id"];
    assert_ne!(current, before);
    send(&router, registration_version(single(10), 1)).await;
    let fresh = send(&router, heartbeat(ack(before))).await;
    assert_eq!(fresh["gateway_transition"]["retiring"], pending);
    let after = &fresh["gateway_transition"]["id"];
    assert_ne!(after, before);
    let final_snapshot = send(&router, heartbeat(ack(after))).await;
    assert!(final_snapshot.get("gateway_transition").is_none());
    load_node_registry(&state).unwrap();
    assert_eq!(request_for_orphan_target(&state).await, StatusCode::OK);
    // A new agent still reports its immutable local bootstrap at every restart.
    let summary = send(&router, registration_version(single(10), 1)).await;
    assert!(summary.get("pendingGatewayAddresses").is_none());
    assert_eq!(summary["network"]["gateway_ipv4"], "10.88.0.12/24");
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn old_nodes_keep_bootstrap_reserved_until_an_upgraded_node_confirms() {
    let state = fixture();
    let router = app(state.clone());
    address_pools::initialize(&state).unwrap();
    send(&router, settings(&single(11))).await;
    let legacy = send(&router, registration(single(10))).await;
    assert_eq!(legacy["gatewayUpgradeRequired"], true);
    conflict(&router, connect(), "升级").await;
    let old = send(&router, heartbeat(json!({}))).await;
    let id = &old["gateway_transition"]["id"];
    assert!(id.is_string());
    let ignored = send(&router, heartbeat(ack(id))).await;
    assert_eq!(ignored["gateway_transition"]["id"], *id);
    assert_eq!(
        request_for_orphan_target(&state).await,
        StatusCode::CONFLICT
    );
    send(&router, registration_version(single(10), 1)).await;
    let fresh = send(&router, heartbeat(json!({}))).await;
    send(&router, heartbeat(ack(&fresh["gateway_transition"]["id"]))).await;
    assert_eq!(request_for_orphan_target(&state).await, StatusCode::OK);
    // An agent that would install the stale address cannot register again.
    let response = router
        .clone()
        .oneshot(registration(single(10)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    // Restore the pre-upgrade capability marker to exercise recovery when
    // older masters had already reassigned the local bootstrap to a user.
    state
        .nodes
        .write()
        .unwrap()
        .get_mut("node-a")
        .unwrap()
        .gateway_protocol = 0;
    let upgraded = send(&router, registration_version(single(10), 1)).await;
    assert_eq!(upgraded["pendingGatewayAddresses"], json!(["10.88.0.10"]));
}

#[tokio::test]
async fn prefix_only_changes_and_reverts_never_retire_the_active_host() {
    let state = fixture();
    let router = app(state.clone());
    let old = json!({"dns_servers":[],"gateway_ipv6":"fd88:1000::10/64"});
    let prefix = json!({"dns_servers":[],"gateway_ipv6":"fd88:1000:0:0:0:0:0:10/96"});
    let moved = json!({"dns_servers":[],"gateway_ipv6":"fd88:1000::11/64"});
    send(&router, registration_version(old.clone(), 1)).await;
    let reply = send(&router, heartbeat(json!({"network":prefix}))).await;
    assert!(reply.get("gateway_transition").is_none());
    let reply = send(&router, heartbeat(json!({"network":moved}))).await;
    assert_eq!(
        reply["gateway_transition"]["retiring"],
        json!(["fd88:1000::10"])
    );
    let mut report = ack(&reply["gateway_transition"]["id"]);
    report["network"] = old;
    let reply = send(&router, heartbeat(report)).await;
    assert_eq!(
        reply["gateway_transition"]["retiring"],
        json!(["fd88:1000::11"])
    );
}

#[tokio::test]
async fn offline_changes_are_bounded_and_can_be_rolled_back_or_acknowledged() {
    let router = app(fixture());
    send(&router, registration_version(single(10), 1)).await;
    for last in 11..=42 {
        send(&router, settings(&single(last))).await;
    }
    let response = router.clone().oneshot(settings(&single(43))).await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    send(&router, settings(&single(10))).await;
    let snapshot = send(&router, heartbeat(json!({}))).await;
    let hosts = snapshot["gateway_transition"]["retiring"]
        .as_array()
        .unwrap();
    assert_eq!(hosts.len(), 32);
    assert!(!hosts.contains(&json!("10.88.0.10")));
    send(
        &router,
        heartbeat(ack(&snapshot["gateway_transition"]["id"])),
    )
    .await;
    send(&router, settings(&single(43))).await;
}
