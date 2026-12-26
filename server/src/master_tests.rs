use super::*;
use crate::{test_database::TestDatabase, tests::test_state};
use axum::{body::to_bytes, http::Request};
use pmman_protocol::{
    AppliedPortForward,
    PortForwardProtocol::{Tcp, Udp},
};
use port_forward::{EntryRecord, PolicyRecord, PortRange};
use serde_json::{json, Value};
use tower::ServiceExt;

#[path = "control_recovery_tests.rs"]
mod recovery;

fn fixture() -> AppState {
    let state = test_state();
    for username in ["admin", "u1"] {
        state.sessions.write().unwrap().insert(
            username.into(),
            Session {
                username: username.into(),
                user_id: username.into(),
                expires_at: Utc::now() + Duration::minutes(10),
            },
        );
    }
    state
}
fn request(method: &str, path: &str, user: &str, data: Value) -> Request<Body> {
    let mut request = Request::builder()
        .uri(path)
        .method(method)
        .header(header::CONTENT_TYPE, "application/json");
    if !user.is_empty() {
        request = request.header(header::AUTHORIZATION, format!("Bearer {user}"));
    }
    request.body(Body::from(data.to_string())).unwrap()
}
async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}
fn entry(id: &str, port: u16) -> EntryRecord {
    EntryRecord {
        entry_id: id.into(),
        name: id.into(),
        node_id: "node-a".into(),
        public_address: "203.0.113.8".into(),
        hostname: None,
        family: "ipv4".into(),
        protocols: vec![Tcp, Udp],
        ranges: vec![PortRange {
            start: port,
            end: port + 8,
        }],
        reserved_ports: vec![port],
        enabled: true,
    }
}
fn policy(ids: &[&str]) -> PolicyRecord {
    PolicyRecord {
        enabled: true,
        max_active_forwards: 4,
        allowed_entry_ids: ids.iter().map(|s| s.to_string()).collect(),
        allowed_protocols: vec![Tcp],
        allowed_target_ports: Some(vec![80]),
        allowed_families: vec!["ipv4".into()],
    }
}

#[tokio::test]
async fn metrics_are_admin_only_and_requests_are_bounded_before_hashing() {
    let router = app(fixture());
    for (who, expected) in [("", 401), ("u1", 403)] {
        let response = router
            .clone()
            .oneshot(request("GET", "/v1/admin/metrics", who, Value::Null))
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), expected);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(json_body(response).await["error"].is_string());
    }
    let mut req = request("GET", "/v1/admin/users", "admin", Value::Null);
    req.headers_mut().append(
        header::AUTHORIZATION,
        header::HeaderValue::from_static("Bearer admin"),
    );
    assert_eq!(
        router.clone().oneshot(req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    for i in 0..31 {
        let payload = if i == 0 {
            json!({"username":"x".repeat(9000)})
        } else {
            json!({})
        };
        let response = router
            .clone()
            .oneshot(request("POST", "/v1/auth/login", "", payload))
            .await
            .unwrap();
        assert_eq!(
            response.status().as_u16(),
            match i {
                0 => 413,
                30 => 429,
                _ => 422,
            }
        );
        if i == 30 {
            assert_eq!(response.headers()[header::RETRY_AFTER], "60");
        }
    }
    let metrics = router
        .oneshot(request("GET", "/v1/admin/metrics", "admin", Value::Null))
        .await
        .unwrap();
    assert_eq!(metrics.status(), StatusCode::OK);
    let data = json_body(metrics).await;
    assert_eq!(data["requests_total"], 34);
    assert_eq!(data["responses_4xx"], 34);
    assert_eq!(data["rate_limited_total"], 1);
    assert_eq!(data["requests_in_flight"], 1);
    assert_eq!(data["database_schema_version"], db::SCHEMA_VERSION);
    assert!(data
        .as_object()
        .unwrap()
        .values()
        .all(|v| v.is_number() || v.is_boolean()));
}

#[test]
fn addressable_names_and_project_route_tables_are_required() {
    for value in [".", ".."] {
        assert!(!valid_username(value));
        assert!(port_forward::validate_entry(&entry(value, 18000)).is_err());
    }
    for reserved in [
        "main",
        "default",
        "local",
        "all",
        "unspec",
        "253",
        "254",
        "255",
        "0",
        "0376",
        "0xFE",
        "4294967296",
        "-a",
        ".a",
    ] {
        assert!(validate_route_table(reserved).is_err());
    }
    for safe in ["51880", "ospf_return"] {
        assert!(validate_route_table(safe).is_ok());
    }
    for invalid in [
        "bad;host:4000",
        "-host:4000",
        "[bad]:4000",
        "..:4000",
        "0.0.0.0:1",
        "host:0",
    ] {
        assert!(!valid_wireguard_endpoint(invalid));
    }
}

#[tokio::test]
async fn pending_network_can_be_edited_but_disabled_node_only_gets_cleanup() {
    let state = fixture();
    let router = app(state.clone());
    let update = request(
        "POST",
        "/v1/admin/nodes/node-a",
        "admin",
        json!({"enabled":true,"name":"Pending","network":{"dns_servers":[],"gateway_ipv4":"10.88.0.1/24"}}),
    );
    assert_eq!(
        router.clone().oneshot(update).await.unwrap().status(),
        StatusCode::OK
    );
    assert!(state.nodes.read().unwrap()["node-a"]
        .network_override
        .is_some());
    let form = request(
        "POST",
        "/v1/admin/nodes",
        "admin",
        json!({"node_id":"api-node","name":"Remote","network":{
        "dns_servers":[],"gateway_ipv4":"10.88.0.1/24"}}),
    );
    assert_eq!(
        router.clone().oneshot(form).await.unwrap().status(),
        StatusCode::OK
    );
    assert!(state.nodes.read().unwrap()["api-node"]
        .network_override
        .is_some());
    let (token, key) = {
        let mut nodes = state.nodes.write().unwrap();
        let n = nodes.get_mut("node-a").unwrap();
        n.enabled = false;
        n.registered = true;
        (n.node_token.clone(), STANDARD.encode([42; 32]))
    };
    let registration = json!({"node_id":"node-a","name":"A","wireguard_endpoint":"a.example:21001",
        "probe_endpoint":"a.example:21002","server_public_key":key});
    for (method, path, body) in [
        ("POST", "/v1/nodes/register", registration),
        ("GET", "/v1/nodes/node-a/resource", json!({})),
    ] {
        let mut req = request(method, path, "", body);
        req.headers_mut()
            .insert("x-pmman-node-token", token.parse().unwrap());
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let mut req = request(
        "POST",
        "/v1/nodes/node-a/heartbeat",
        "",
        json!({"cleanup_ok":true}),
    );
    req.headers_mut()
        .insert("x-pmman-node-token", token.parse().unwrap());
    let response = router.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let reply = json_body(response).await;
    for key in ["active", "relay_peers", "port_forwards"] {
        assert_eq!(reply[key], json!([]));
    }
    assert!(reply["release"].is_null());
}

#[tokio::test]
async fn cannot_disable_self_and_user_list_includes_grants() {
    let state = fixture();
    let router = app(state.clone());
    let response = router
        .clone()
        .oneshot(request(
            "POST",
            "/v1/admin/users/admin/status",
            "admin",
            json!({"enabled":false}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(state.users.read().unwrap()["admin"].enabled);
    let response = router
        .oneshot(request("GET", "/v1/admin/users", "admin", Value::Null))
        .await
        .unwrap();
    let data = json_body(response).await;
    assert!(data
        .as_array()
        .unwrap()
        .iter()
        .all(|u| u["port_forward_policy"]["enabled"] == false));
}

#[tokio::test(start_paused = true)]
async fn forwarding_uses_intersection_and_explicit_unknown_ids_never_fall_back() {
    let state = fixture();
    let id = Uuid::new_v4();
    state.devices.write().unwrap().insert(
        id,
        serde_json::from_value(json!({
            "device_id":id,"user_id":"u1","username":"u1","public_key":"test","node_id":"node-a",
            "ipv4":"10.88.0.10","ipv6":"fd88:1000::a","ipv4_mode":"internal","ipv6_mode":"internal",
            "status":"active","config_version":1,"last_seen_at":Utc::now()
        }))
        .unwrap(),
    );
    {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("node-a").unwrap();
        node.registered = true;
        node.last_seen_at = Utc::now();
    }
    let mut first = entry("a", 20000);
    first.protocols = vec![Udp];
    let mut full = entry("b", 21000);
    full.ranges[0].end = 21000;
    for e in [first, full, entry("c", 22000)] {
        state.port_forward_store.save_entry(&e).unwrap();
    }
    state
        .port_forward_store
        .save_policy("u1", &policy(&["a", "b", "c"]))
        .unwrap();
    let router = app(state.clone());
    let list = router
        .clone()
        .oneshot(request(
            "GET",
            "/v1/client/port-forwards/entries",
            "u1",
            Value::Null,
        ))
        .await
        .unwrap();
    let values = json_body(list).await;
    assert_eq!(values.as_array().unwrap().len(), 2);
    assert_eq!(values[1]["protocols"], json!(["tcp"]));
    let create = |entry_id: Option<&str>| {
        request(
            "POST",
            "/v1/client/port-forwards",
            "u1",
            json!({
                "device_id":id,"entry_id":entry_id,"protocols":["tcp"],"target_port":80
            }),
        )
    };
    assert_eq!(
        router
            .clone()
            .oneshot(create(Some("missing")))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(state.port_forward_store.active_count("u1").unwrap(), 0);
    let task = tokio::spawn(router.oneshot(create(None)));
    tokio::task::yield_now().await;
    let row = state
        .port_forward_store
        .allocations(None)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(row.entry_id, "c");
    state
        .port_forward_store
        .reconcile(
            "node-a",
            &[],
            &[AppliedPortForward {
                forward_id: row.forward_id,
                config_version: row.config_version,
            }],
            &[],
        )
        .unwrap();
    assert_eq!(task.await.unwrap().unwrap().status(), StatusCode::OK);
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_upgrades_v6_and_rejects_future_or_invalid_schema_atomically() {
    let db = TestDatabase::new();
    let mut c = db.client();
    c.batch_execute("CREATE TABLE schema_migrations(version BIGINT PRIMARY KEY,applied_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP);
        INSERT INTO schema_migrations(version) SELECT generate_series(1,6)").unwrap();
    for sql in [
        include_str!("migrations/001_documents.sql"),
        include_str!("migrations/002_forwarding.sql"),
        include_str!("migrations/003_invitations.sql"),
        include_str!("migrations/004_registration_history.sql"),
        include_str!("migrations/005_address_pools.sql"),
        include_str!("migrations/006_node_access.sql"),
    ] {
        c.batch_execute(sql).unwrap();
    }
    c.batch_execute(
        "INSERT INTO pmman_documents(document_key,payload,revision) VALUES('users','{}',3);
        INSERT INTO forward_entries(entry_id,node_id,name,public_address,family,protocols,enabled)
         VALUES('entry','node','test','203.0.113.1','invalid','[]',true)",
    )
    .unwrap();
    assert!(db::PgStore::connect(&db.url).is_err());
    assert_eq!(
        c.query_one("SELECT max(version) FROM schema_migrations", &[])
            .unwrap()
            .get::<_, i64>(0),
        6
    );
    c.batch_execute("UPDATE forward_entries SET family='ipv4'")
        .unwrap();
    let store = db::PgStore::connect(&db.url).unwrap();
    store.migrate().unwrap();
    assert_eq!(store.get_document("users").unwrap().as_deref(), Some("{}"));
    assert_eq!(
        c.query_one(
            "SELECT revision FROM pmman_documents WHERE document_key='users'",
            &[]
        )
        .unwrap()
        .get::<_, i64>(0),
        3
    );
    assert!(c
        .batch_execute("INSERT INTO forward_entry_ranges VALUES('entry',0,65536)")
        .is_err());
    c.batch_execute("INSERT INTO schema_migrations(version) VALUES(999)")
        .unwrap();
    assert!(store.migrate().is_err());
    assert_eq!(
        c.query_one("SELECT max(version) FROM schema_migrations", &[])
            .unwrap()
            .get::<_, i64>(0),
        999
    );
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_quota_races_and_policy_changes_cannot_revive_orphaned_forwards() {
    let db = TestDatabase::new();
    let database = db::PgStore::connect(&db.url).unwrap();
    let store = port_forward::PortForwardStore::from_database(&database);
    let entry = entry("e", 21000);
    store.save_entry(&entry).unwrap();
    assert_eq!(store.entries().unwrap(), vec![entry.clone()]);
    let mut p = policy(&["e"]);
    p.max_active_forwards = 1;
    store.save_policy("u1", &p).unwrap();
    assert_eq!(store.policies().unwrap()["u1"], p);
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let mut records = Vec::new();
    std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for _ in 0..8 {
            let gate = barrier.clone();
            let store = store.clone();
            let entry = entry.clone();
            threads.push(scope.spawn(move || {
                gate.wait();
                store.allocate(
                    "u1",
                    "u1",
                    Uuid::new_v4(),
                    &entry,
                    &[Tcp],
                    "10.88.0.2:80".parse().unwrap(),
                )
            }));
        }
        for t in threads {
            if let Ok(row) = t.join().unwrap() {
                records.push(row);
            }
        }
    });
    assert_eq!(records.len(), 1);
    let row = records.pop().unwrap();
    assert_eq!(store.counts().unwrap()["e"], 1);
    let report = [AppliedPortForward {
        forward_id: row.forward_id.clone(),
        config_version: row.config_version,
    }];
    store.reconcile("node-b", &[], &report, &[]).unwrap();
    assert_eq!(
        store.allocation(&row.forward_id).unwrap().unwrap().state,
        "pending"
    );
    store.reconcile("node-a", &[], &report, &[]).unwrap();
    assert_eq!(store.desired("node-a").unwrap().0.len(), 1);
    let mut c = db.client();
    c.batch_execute("CREATE FUNCTION block_release() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RAISE EXCEPTION 'injected'; END$$;
        CREATE TRIGGER block_release BEFORE UPDATE ON port_forward_allocations FOR EACH ROW EXECUTE FUNCTION block_release();").unwrap();
    p.enabled = false;
    assert!(store.save_policy("u1", &p).is_err());
    assert!(store.policy("u1").unwrap().enabled);
    c.batch_execute("DROP TRIGGER block_release ON port_forward_allocations")
        .unwrap();
    store.disconnect_device(row.device_id).unwrap();
    store.save_policy("u1", &p).unwrap();
    store.reconcile("node-a", &[], &report, &[]).unwrap();
    assert_eq!(
        store.allocation(&row.forward_id).unwrap().unwrap().state,
        "releasing"
    );
    assert!(store.delete_entry("e").is_err());
    store
        .reconcile("node-b", std::slice::from_ref(&row.forward_id), &[], &[])
        .unwrap();
    assert_eq!(store.active_count("u1").unwrap(), 1);
    store
        .reconcile("node-a", std::slice::from_ref(&row.forward_id), &[], &[])
        .unwrap();
    store.delete_entry("e").unwrap();
    assert!(store.entries().unwrap().is_empty());
    assert_eq!(store.history(Some("u1")).unwrap().len(), 1);
    assert!(store.save_entry(&entry).is_err());
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_node_credentials_upgrade_and_durable_enrollment_rollback() {
    let db = TestDatabase::new();
    let database = Arc::new(db::PgStore::connect(&db.url).unwrap());
    let mut state = fixture();
    state.database = Some(database.clone());
    state.port_forward_store = port_forward::PortForwardStore::from_database(&database);
    let old = Uuid::new_v4().to_string();
    state
        .nodes
        .write()
        .unwrap()
        .get_mut("node-a")
        .unwrap()
        .node_token = old.clone();
    let payload = serde_json::to_string(&*state.nodes.read().unwrap()).unwrap();
    database.put_document("nodes", &payload).unwrap();
    load_node_registry(&state).unwrap();
    load_node_registry(&state).unwrap();
    assert!(!database
        .get_document("nodes")
        .unwrap()
        .unwrap()
        .contains(&old));
    let node = state.nodes.read().unwrap()["node-a"].clone();
    assert!(valid_node_token(&node, &old));
    assert!(!valid_node_token(&node, &node.node_token));
    db.client().batch_execute("CREATE FUNCTION block_entry() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RAISE EXCEPTION 'injected'; END$$;
        CREATE TRIGGER block_entry BEFORE INSERT ON node_access_entries FOR EACH ROW EXECUTE FUNCTION block_entry();").unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let registration = json!({"node_id":"node-a","name":"A","wireguard_endpoint":"a.example:21001",
        "probe_endpoint":"a.example:21002","server_public_key":STANDARD.encode([42;32])});
    let mut req = request("POST", "/v1/nodes/register", "", registration);
    req.headers_mut()
        .insert("x-pmman-node-token", old.parse().unwrap());
    let before = database.get_document("nodes").unwrap();
    let response = runtime.block_on(app(state.clone()).oneshot(req)).unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(database.get_document("nodes").unwrap(), before);
    assert!(!state.nodes.read().unwrap()["node-a"].registered);
    assert!(database.list_node_access_entries().unwrap().is_empty());
}

async fn request_for_orphan_target(state: &AppState) -> StatusCode {
    let revision = state
        .address_pools
        .read()
        .unwrap()
        .as_ref()
        .unwrap()
        .revision;
    let reserve = request(
        "POST",
        "/v1/admin/users/u1/address-policy",
        "admin",
        json!({"revision":revision,"ipv4":{"mode":"pool_fixed","address":"10.88.0.10"},"ipv6":{"mode":"automatic"}}),
    );
    app(state.clone()).oneshot(reserve).await.unwrap().status()
}

fn legacy_device() -> Device {
    serde_json::from_value(json!({
        "device_id":Uuid::new_v4(),"user_id":"u1","username":"u1","public_key":STANDARD.encode([77u8;32]),
        "node_id":"legacy","ipv4":"10.88.0.10","ipv6":"fd88:1000::a","ipv4_mode":"internal","ipv6_mode":"internal",
        "status":"active","config_version":1,"last_seen_at":Utc::now()
    })).unwrap()
}

#[tokio::test(start_paused = true)]
async fn historical_legacy_node_is_physical_and_cleanup_errors_never_confirm_removal() {
    let state = fixture();
    let router = app(state.clone());
    let create = request(
        "POST",
        "/v1/admin/nodes",
        "admin",
        json!({"node_id":"legacy","name":"reserved"}),
    );
    assert_eq!(
        router.clone().oneshot(create).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let mut device = legacy_device();
    let id = device.device_id;
    device.entry_id = Some("legacy-default".into());
    {
        let mut nodes = state.nodes.write().unwrap();
        let mut node = nodes.remove("node-a").unwrap();
        node.node_id = "legacy".into();
        node.registered = true;
        node.wireguard_endpoint = "service.example:21101".into();
        node.probe_endpoint = "service.example:21102".into();
        node.server_public_key = STANDARD.encode([42u8; 32]);
        node.last_seen_at = Utc::now();
        node.applied = vec![AppliedNodePeer {
            device_id: id,
            public_key: device.public_key.clone(),
            config_version: 1,
        }];
        state
            .node_access_entries
            .write()
            .unwrap()
            .insert("legacy-default".into(), default_access_entry(&node));
        nodes.insert("legacy".into(), node);
    }
    state.devices.write().unwrap().insert(id, device.clone());
    let req = request(
        "GET",
        &format!("/v1/devices/{id}/config"),
        "u1",
        Value::Null,
    );
    let response = router.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let config = json_body(response).await;
    assert_eq!(config["endpoint"], "service.example:21101");
    assert_eq!(config["physical_node_id"], "legacy");
    state
        .devices
        .write()
        .unwrap()
        .get_mut(&id)
        .unwrap()
        .last_seen_at = Utc::now() - Duration::seconds(61);
    expire_client_leases(&state, Utc::now()).unwrap();
    assert_eq!(state.devices.read().unwrap()[&id].status, "revoked");
    state.devices.write().unwrap().insert(id, device.clone());
    let task = tokio::spawn(router.oneshot(request(
        "POST",
        &format!("/v1/devices/{id}/revoke"),
        "u1",
        json!({"public_key":device.public_key}),
    )));
    tokio::task::yield_now().await;
    {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("legacy").unwrap();
        node.cleanup_ok = true;
        node.applied.clear();
        node.last_seen_at = Utc::now();
        node.sync_errors = vec![NodeSyncError {
            device_id: id,
            public_key: device.public_key.clone(),
            config_version: 1,
            error: "pending".into(),
        }];
    }
    assert_eq!(task.await.unwrap().unwrap().status(), StatusCode::ACCEPTED);
    assert!(!user_deletion::prior_device_cleanup_confirmed(
        &state, &device
    ));
}

#[tokio::test]
async fn node_partial_update_preserves_route_table_and_null_clears_it() {
    let state = fixture();
    state
        .nodes
        .write()
        .unwrap()
        .get_mut("node-a")
        .unwrap()
        .route_table = Some("51888".into());
    let router = app(state.clone());
    for (input, expected) in [
        (
            json!({"enabled":true,"name":"updated","wireguard_endpoint":"","probe_endpoint":""}),
            Some("51888"),
        ),
        (json!({"enabled":true,"route_table":null}), None),
    ] {
        let response = router
            .clone()
            .oneshot(request("POST", "/v1/admin/nodes/node-a", "admin", input))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            state.nodes.read().unwrap()["node-a"].route_table.as_deref(),
            expected
        );
    }
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_gateway_failure_compensates_kernel_and_stale_forwards_are_never_granted() {
    use std::cell::RefCell;
    let db = TestDatabase::new();
    let database = Arc::new(db::PgStore::connect(&db.url).unwrap());
    let mut state = fixture();
    state.database = Some(database.clone());
    state.port_forward_store = port_forward::PortForwardStore::from_database(&database);
    persist_users(&state, &state.users.read().unwrap()).unwrap();
    address_pools::initialize(&state).unwrap();
    let unavailable = request(
        "POST",
        "/v1/devices/register",
        "u1",
        json!({"public_key":STANDARD.encode([50u8;32])}),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(
        runtime
            .block_on(app(state.clone()).oneshot(unavailable))
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(state.devices.read().unwrap().is_empty());
    let previous = legacy_device();
    let mut next = previous.clone();
    next.public_key = STANDARD.encode([55u8; 32]);
    next.config_version += 1;
    let replacement = HashMap::from([(next.device_id, next.clone())]);
    let mut client = db.client();
    client.batch_execute("CREATE FUNCTION reject_write() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RAISE EXCEPTION 'injected'; END$$;
        CREATE TRIGGER reject_gateway BEFORE INSERT OR UPDATE ON pmman_documents FOR EACH ROW EXECUTE FUNCTION reject_write()").unwrap();
    for reject_install in [false, true] {
        let peers = RefCell::new(HashSet::from([previous.public_key.clone()]));
        let mut snapshot = state.address_pools.read().unwrap().clone().unwrap();
        let publish = publish_peer(
            Some(&previous),
            &next,
            |device| {
                peers.borrow_mut().insert(device.public_key.clone());
                if reject_install && next.public_key == device.public_key {
                    return Err("injected".into());
                }
                Ok(())
            },
            |key| {
                peers.borrow_mut().remove(key);
                Ok(())
            },
            || {
                address_pools::save_generation(
                    &state,
                    snapshot.revision,
                    &mut snapshot,
                    &state.users.read().unwrap(),
                    &replacement,
                    true,
                    None,
                )
            },
        );
        assert!(publish.is_err());
        assert_eq!(
            peers.into_inner(),
            HashSet::from([previous.public_key.clone()])
        );
        assert!(database.get_document("devices").unwrap().is_none());
        assert_eq!(
            client
                .query_one("SELECT count(*) FROM address_leases", &[])
                .unwrap()
                .get::<_, i64>(0),
            0
        );
    }
    client
        .batch_execute("DROP TRIGGER reject_gateway ON pmman_documents")
        .unwrap();
    let store = &state.port_forward_store;
    let e = entry("orphan", 20000);
    store.save_entry(&e).unwrap();
    store.save_policy("u1", &policy(&["orphan"])).unwrap();
    let lease = store
        .allocate(
            "u1",
            "u1",
            next.device_id,
            &e,
            &[Tcp],
            "10.88.0.10:80".parse().unwrap(),
        )
        .unwrap();
    store
        .set_state(&lease.forward_id, "active", None, None)
        .unwrap();
    load_device_registry(&state).unwrap();
    let (desired, revoked) = store.desired("node-a").unwrap();
    assert!(desired.is_empty());
    assert_eq!(revoked, vec![lease.forward_id]);
    assert_eq!(store.active_count("u1").unwrap(), 1);
    let reserve = || request_for_orphan_target(&state);
    // A repeated restart cannot release the address of an absent device.
    load_device_registry(&state).unwrap();
    lifecycle::confirm_orphans(&state, "node-b", &revoked);
    assert_eq!(runtime.block_on(reserve()), StatusCode::CONFLICT);
    let token = {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("node-a").unwrap();
        node.registered = true;
        node.node_token.clone()
    };
    let mut heartbeat = request(
        "POST",
        "/v1/nodes/node-a/heartbeat",
        "",
        json!({"released_forward_ids":revoked}),
    );
    heartbeat
        .headers_mut()
        .insert("x-pmman-node-token", token.parse().unwrap());
    assert_eq!(
        runtime
            .block_on(app(state.clone()).oneshot(heartbeat))
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(store.active_count("u1").unwrap(), 0);
    assert_eq!(runtime.block_on(reserve()), StatusCode::OK);
}

#[tokio::test]
async fn replacing_invalid_geosite_does_not_require_reading_the_old_payload() {
    let mut state = fixture();
    let temp = env::temp_dir().join(format!("pmman-geosite-test-{}", Uuid::new_v4()));
    fs::create_dir(&temp).unwrap();
    fs::write(temp.join("manifest.json"), b"{}").unwrap();
    state.geosite_dir = Some(temp.clone());
    let mut body = Vec::new();
    for (name, value) in [
        ("version", "2026-test"),
        ("domestic", "cn"),
        ("foreign", "us"),
    ] {
        body.extend(
            format!(
                "--upload\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend(b"--upload\r\nContent-Disposition: form-data; name=\"file\"; filename=\"geosite.dat\"\r\n\r\n");
    body.extend(
        b"\x0a\x0b\x0a\x02cn\x12\x05\x08\x02\x12\x01a\x0a\x0b\x0a\x02us\x12\x05\x08\x02\x12\x01b",
    );
    body.extend(b"\r\n--upload--\r\n");
    let req = Request::builder()
        .method("POST")
        .uri("/v1/admin/geosite")
        .header(header::AUTHORIZATION, "Bearer admin")
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=upload")
        .body(Body::from(body))
        .unwrap();
    let response = app(state.clone()).oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(current_geosite(&state).unwrap().is_some());
    fs::remove_dir_all(temp).unwrap();
}

#[tokio::test]
async fn expected_account_id_protects_all_sensitive_reads_and_writes() {
    let state = fixture();
    let router = app(state.clone());
    let original = state.users.read().unwrap()["u1"].password_hash.clone();
    for (method, suffix, body) in [
        ("DELETE", "", Value::Null),
        ("POST", "/status", json!({"enabled":false})),
        ("POST", "/password", json!({"password":"stale-password"})),
        (
            "POST",
            "/capabilities",
            json!({"allow_ipv4_global":true,"allow_ipv6_global":false,
            "allow_ipv4_split":false,"allow_ipv6_split":false}),
        ),
        ("GET", "/address-policy", Value::Null),
        (
            "POST",
            "/address-policy",
            json!({"revision":1,"ipv4":{"mode":"automatic"},"ipv6":{"mode":"automatic"}}),
        ),
        ("GET", "/invitation-policy", Value::Null),
        (
            "POST",
            "/invitation-policy",
            json!(pmman_protocol::invitations::InvitationPolicy::default()),
        ),
        ("GET", "/port-forward-policy", Value::Null),
        ("POST", "/port-forward-policy", json!(policy(&[]))),
    ] {
        let mut req = request(
            method,
            &format!("/v1/admin/users/u1{suffix}"),
            "admin",
            body,
        );
        req.headers_mut().insert(
            "x-pmman-expected-user-id",
            header::HeaderValue::from_static("former-user"),
        );
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT, "{method} {suffix}");
    }
    let user = &state.users.read().unwrap()["u1"];
    assert!(user.enabled && !user.allow_ipv4_global && user.password_hash == original);
}

#[tokio::test]
async fn password_error_does_not_invalidate_an_authorized_session() {
    let state = fixture();
    let router = app(state);
    let req = request(
        "POST",
        "/v1/auth/password",
        "admin",
        json!({"current_password":"wrong","new_password":"replacement"}),
    );
    let response = router.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(response.headers()["x-pmman-password-incorrect"], "true");
    assert_eq!(
        router
            .oneshot(request("GET", "/v1/admin/users", "admin", Value::Null))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

#[test]
fn enrollment_cannot_target_loopback_or_invalid_gateway_addresses() {
    assert!(validate_optional_linux_interface(Some("lo")).is_err());
    for ip in [
        "0.0.0.0/24",
        "203.0.113.10/0",
        "224.0.0.1/32",
        "::/128",
        "ff02::1/64",
        "2001:db8::1/0",
    ] {
        let mut network = NodeNetworkConfig::default();
        if ip.contains(':') {
            network.gateway_ipv6 = Some(ip.into());
        } else {
            network.gateway_ipv4 = Some(ip.into());
        }
        assert!(validate_node_network(&network).is_err());
    }
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn conditional_entry_upsert_has_one_creator_and_does_not_reuse_archives() {
    use port_forward::EntryPrecondition::{Absent, Present};
    let db = TestDatabase::new();
    let database = db::PgStore::connect(&db.url).unwrap();
    let store = port_forward::PortForwardStore::from_database(&database);
    let initial = entry("exclusive", 27000);
    assert!(!store.save_entry_if(&initial, Present).unwrap());
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let count = std::thread::scope(|scope| {
        let mut handles = vec![];
        for index in 0..8 {
            let mut candidate = initial.clone();
            candidate.name = format!("test-{index}");
            let gate = barrier.clone();
            let store = &store;
            handles.push(scope.spawn(move || {
                gate.wait();
                store.save_entry_if(&candidate, Absent).unwrap()
            }));
        }
        handles
            .into_iter()
            .map(|h| usize::from(h.join().unwrap()))
            .sum::<usize>()
    });
    assert_eq!(count, 1);
    assert!(store.save_entry_if(&initial, Present).unwrap());
    store.delete_entry(&initial.entry_id).unwrap();
    assert!(!store.save_entry_if(&initial, Present).unwrap());
    assert!(!store.save_entry_if(&initial, Absent).unwrap());
    assert!(store.entries().unwrap().is_empty());
}

#[tokio::test]
async fn existing_client_sessions_receive_current_traffic_grants_with_the_node_list() {
    let state = fixture();
    let router = app(state.clone());
    for (v4, v6, expected) in [
        (true, false, "internal,ipv4_global"),
        (false, true, "internal,ipv6_split"),
        (false, false, "internal"),
    ] {
        let changed=router.clone().oneshot(request("POST","/v1/admin/users/u1/capabilities","admin",json!({
            "allow_ipv4_global":v4,"allow_ipv6_global":false,"allow_ipv4_split":false,"allow_ipv6_split":v6
        }))).await.unwrap();
        assert!(changed.status().is_success());
        let response = router
            .clone()
            .oneshot(request("GET", "/v1/client/nodes", "u1", Value::Null))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[pmman_protocol::control::MODES_HEADER],
            expected
        );
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(json_body(response).await.is_array());
    }
}

#[test]
#[ignore = "dedicated PostgreSQL"]
fn postgres_only_rejects_overlapping_enabled_public_listener_ports() {
    let db = TestDatabase::new();
    let database = db::PgStore::connect(&db.url).unwrap();
    let store = port_forward::PortForwardStore::from_database(&database);
    let mut first = entry("first", 30000);
    first.protocols = vec![Tcp];
    let mut second = entry("second", 30007);
    second.protocols = vec![Tcp];
    store.save_entry(&first).unwrap();
    assert!(store.save_entry(&second).unwrap_err().contains("30008"));
    second.protocols = vec![Udp];
    store.save_entry(&second).unwrap();
    second.protocols = vec![Tcp];
    second.enabled = false;
    store.save_entry(&second).unwrap();
    second.enabled = true;
    assert!(store.save_entry(&second).is_err());
    second.reserved_ports.push(30008);
    store.save_entry(&second).unwrap();
    second.public_address = "203.0.113.9".into();
    second.reserved_ports.clear();
    store.save_entry(&second).unwrap();
    assert_eq!(store.entries().unwrap().len(), 2);
}

#[tokio::test]
async fn compact_poll_and_directory_preserve_large_routes_for_legacy_clients_only() {
    use pmman_protocol::control::{COMPACT_NETWORK_VIEW, NETWORK_VIEW_HEADER};
    let state = fixture();
    let router = app(state.clone());
    let routes4: Vec<_> = (0..100_000u32)
        .map(|n| format!("{}/32", Ipv4Addr::from(0x08000000 + n)))
        .collect();
    let routes6: Vec<_> = (0..100_000u32)
        .map(|n| {
            format!(
                "2001:0db8:1111:2222:3333:4444:{:04x}:{:04x}/128",
                n >> 16,
                n & 0xffff
            )
        })
        .collect();
    let mut req = request(
        "POST",
        "/v1/nodes/register",
        "",
        json!({
            "node_id":"node-a","name":"A","wireguard_endpoint":"a.example:21001",
            "probe_endpoint":"a.example:21002","server_public_key":STANDARD.encode([42; 32]),
            "network":{"dns_servers":["192.0.2.53"],"ipv4_split_routes":routes4,"ipv6_split_routes":routes6}
        }),
    );
    req.headers_mut()
        .insert("x-pmman-node-token", "node-secret".parse().unwrap());
    req.headers_mut()
        .insert("prefer", "return=minimal".parse().unwrap());
    let reply = router.clone().oneshot(req).await.unwrap();
    assert_eq!(reply.status(), StatusCode::NO_CONTENT);
    assert_eq!(reply.headers()["preference-applied"], "return=minimal");
    assert!(to_bytes(reply.into_body(), 1).await.unwrap().is_empty());

    // A legacy consumer gets its original payload. New gateways need only
    // live gateway settings and DNS, not a table used by old Windows clients.
    for compact in [false, true] {
        let mut req = request(
            "POST",
            "/v1/nodes/node-a/heartbeat",
            "",
            json!({"cleanup_ok":true}),
        );
        req.headers_mut()
            .insert("x-pmman-node-token", "node-secret".parse().unwrap());
        if compact {
            req.headers_mut()
                .insert(NETWORK_VIEW_HEADER, COMPACT_NETWORK_VIEW.parse().unwrap());
        }
        let reply = router.clone().oneshot(req).await.unwrap();
        assert_eq!(reply.status(), StatusCode::OK);
        let bytes = to_bytes(reply.into_body(), 16 * 1024 * 1024).await.unwrap();
        if compact {
            assert!(bytes.len() < 4096);
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["network"]["dns_servers"], json!(["192.0.2.53"]));
            assert!(value["network"]["ipv4_split_routes"].is_null());
            assert!(value["network"]["ipv6_split_routes"].is_null());
        } else {
            assert!(bytes.len() > 5 * 1024 * 1024);
        }
    }

    {
        let mut entries = state.node_access_entries.write().unwrap();
        let mut other = entries.values().next().unwrap().clone();
        other.entry_id = "second".into();
        other.is_default = false;
        other.wireguard_endpoint = "b.example:21001".into();
        entries.insert(other.entry_id.clone(), other);
    }
    for compact in [false, true] {
        let mut req = request("GET", "/v1/client/nodes", "u1", Value::Null);
        if compact {
            req.headers_mut()
                .insert(NETWORK_VIEW_HEADER, COMPACT_NETWORK_VIEW.parse().unwrap());
        }
        let reply = router.clone().oneshot(req).await.unwrap();
        assert_eq!(reply.status(), StatusCode::OK);
        let bytes = to_bytes(reply.into_body(), 16 * 1024 * 1024).await.unwrap();
        if compact {
            assert!(bytes.len() < 4096);
            let entries: Vec<pmman_protocol::NodeInfo> = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(entries.len(), 2);
            assert!(entries
                .iter()
                .all(|entry| entry.physical_node_id == "node-a"));
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert!(value[0].get("network").is_none());
        } else {
            assert!(bytes.len() > 10 * 1024 * 1024);
            let entries: Vec<ClientNodeEntrySummary> = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                entries[0]
                    .network
                    .as_ref()
                    .unwrap()
                    .ipv4_split_routes
                    .as_ref()
                    .unwrap()
                    .len(),
                100_000
            );
            assert_eq!(
                entries[1]
                    .network
                    .as_ref()
                    .unwrap()
                    .ipv6_split_routes
                    .as_ref()
                    .unwrap()
                    .len(),
                100_000
            );
        }
    }
    for entry in state.node_access_entries.write().unwrap().values_mut() {
        entry.enabled = false;
    }
    let reply = router
        .oneshot(request("GET", "/v1/client/nodes", "u1", Value::Null))
        .await
        .unwrap();
    assert_eq!(json_body(reply).await, json!([]));
}

#[tokio::test]
async fn conditional_revoke_cannot_disconnect_a_replacement_generation() {
    let state = fixture();
    let router = app(state.clone());
    let mut device = legacy_device();
    device.node_id = "node-a".into();
    let id = device.device_id;
    let path = format!("/v1/admin/devices/{id}/revoke");
    let send = |expected: &str, duplicate: bool| {
        let mut req = request("POST", &path, "admin", Value::Null);
        let header = "x-pmman-expected-device-generation";
        req.headers_mut().append(header, expected.parse().unwrap());
        if duplicate {
            req.headers_mut().append(header, expected.parse().unwrap());
        }
        router.clone().oneshot(req)
    };
    let first = format!("{}:{}", device.config_version, device.public_key);
    device.config_version += 1;
    let current = format!("{}:{}", device.config_version, device.public_key);
    state.devices.write().unwrap().insert(id, device);
    for (expected, duplicate) in [
        (&first, false),
        (&current, true),
        (&"2:other".to_string(), false),
    ] {
        assert_eq!(
            send(expected, duplicate).await.unwrap().status(),
            StatusCode::PRECONDITION_FAILED
        );
        assert_eq!(state.devices.read().unwrap()[&id].status, "active");
    }
    assert_eq!(
        send(&current, false).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(state.devices.read().unwrap()[&id].status, "revoked");
}

#[tokio::test]
async fn expected_node_limit_is_checked_in_the_mutation_lock() {
    let state = fixture();
    let router = app(state.clone());
    let send = |expected: &str, new: u32| {
        let mut req = request(
            "POST",
            "/v1/admin/nodes/node-a",
            "admin",
            json!({
                "enabled":true,"rate_limit":{"uploadMbps":new,"downloadMbps":3}
            }),
        );
        req.headers_mut()
            .insert("x-pmman-expected-node-rate", expected.parse().unwrap());
        router.clone().oneshot(req)
    };
    let (one, two) = tokio::join!(send("0:0", 2), send("0:0", 5));
    let mut outcomes = [
        one.unwrap().status().as_u16(),
        two.unwrap().status().as_u16(),
    ];
    outcomes.sort();
    assert_eq!(outcomes, [200, 412]);
    let rate = {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("node-a").unwrap();
        node.enabled = false;
        node.rate_limit
    };
    let expected = format!("{}:{}", rate.upload_mbps, rate.download_mbps);
    assert_eq!(
        send(&expected, 7).await.unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    let nodes = state.nodes.read().unwrap();
    assert!(!nodes["node-a"].enabled);
    assert_eq!(nodes["node-a"].rate_limit, rate);
}
