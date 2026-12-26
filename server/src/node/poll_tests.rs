//! Exercise the production polling loop, HTTP serialization and kernel
//! reconciliation with a loopback master and private fake kernel inventory.
use super::*;
use axum::{
    http::{HeaderMap, StatusCode, Uri},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::VecDeque;

type Response = (u16, Value);
type Request = (String, Value);

fn poll_with(
    fixture: &KernelFixture,
    responses: Vec<Response>,
    run: impl FnOnce(&mut MasterSync<'_>),
) -> Vec<Request> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let mut config = fixture.state.config.read().unwrap().clone();
    config.master_url = format!("http://{}", listener.local_addr().unwrap());
    let pending = Arc::new(Mutex::new(VecDeque::from(responses)));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let replies = pending.clone();
    let log = requests.clone();
    let handler = move |uri: Uri, headers: HeaderMap, Json(body): Json<Value>| {
        assert_eq!(headers["x-pmman-node-token"], "test-only");
        assert!(!headers.contains_key("authorization"));
        if uri.path() == "/v1/nodes/register" {
            assert_eq!(headers["prefer"], "return=minimal");
        } else {
            assert_eq!(
                headers[pmman_protocol::control::NETWORK_VIEW_HEADER],
                pmman_protocol::control::COMPACT_NETWORK_VIEW
            );
        }
        log.lock().unwrap().push((uri.path().to_owned(), body));
        let (status, body) = replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request");
        async move { (StatusCode::from_u16(status).unwrap(), Json(body)) }
    };
    let app = Router::new()
        .route("/v1/nodes/register", post(handler.clone()))
        .route("/v1/nodes/test/heartbeat", post(handler));
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = std::thread::spawn(move || {
        runtime.block_on(async {
            tokio::select! {
                result = axum::serve(listener, app) => result.unwrap(),
                _ = stopped => (),
            }
        });
    });
    run(&mut MasterSync::new(&config).unwrap());
    stop.send(()).unwrap();
    server.join().unwrap();
    assert!(pending.lock().unwrap().is_empty());
    Arc::try_unwrap(requests).unwrap().into_inner().unwrap()
}

fn active(f: &KernelFixture, key: &str) -> Value {
    json!({
        "active": [{
            "device_id": f.id, "public_key": key, "config_version": 1,
            "ipv4": "10.88.0.10/32", "ipv6": "fd88:1000::a/128"
        }],
        "route_table":"51820",
        "relay_peers": [{"device_id": f.id, "token": "test-relay"}]
    })
}

#[test]
fn registration_replays_the_complete_bootstrap_after_gateway_override_and_master_loss() {
    let f = KernelFixture::new();
    let routes = f.path.join("routes");
    fs::write(&routes, "192.0.2.0/24\n").unwrap();
    {
        let mut config = f.state.config.write().unwrap();
        config.dns_ipv4 = Some("10.88.0.1".into());
        config.dns_ipv6 = Some("fd88:1000::1".into());
        config.ipv4_split_routes_file = Some(routes.to_str().unwrap().to_owned());
    }
    let mut snapshot = active(&f, "live-key");
    // An external resolver exercises address migration without binding the
    // node's real DNS port in this kernel fixture.
    snapshot["network"] = json!({
        "gateway_ipv4": "10.99.0.1/24", "gateway_ipv6": "fd99::1/64",
        "dns_servers": ["192.0.2.53"]
    });
    let requests = poll_with(
        &f,
        vec![
            (200, json!({})),
            (200, snapshot.clone()),
            (503, json!({})),
            (200, json!({})),
            (200, snapshot),
        ],
        |master| {
            assert!(matches!(
                master.poll(&f.state, &f.relay).unwrap(),
                PollResult::Authorized { .. }
            ));
            assert_eq!(
                f.state.config.read().unwrap().ipv4_address.as_deref(),
                Some("10.99.0.1/24")
            );
            assert_eq!(
                f.state.config.read().unwrap().ipv6_address.as_deref(),
                Some("fd99::1/64")
            );
            fs::remove_file(&routes).unwrap();
            assert!(master.poll(&f.state, &f.relay).is_err());
            assert!(!master.registered());
            master.poll(&f.state, &f.relay).unwrap();
            assert!(master.registered());
            assert!(f.read("kernel").contains("live-key"));
        },
    );
    assert_eq!(requests[0].0, "/v1/nodes/register");
    assert_eq!(requests[0], requests[3]);
    let network = &requests[3].1["network"];
    assert_eq!(network["dns_servers"], json!(["10.88.0.1", "fd88:1000::1"]));
    assert_eq!(network["gateway_ipv4"], "10.88.0.1/24");
    assert_eq!(network["gateway_ipv6"], "fd88:1000::1/64");
    assert_eq!(network["ipv4_split_routes"], json!(["192.0.2.0/24"]));
    assert_eq!(requests[4].1["applied"][0]["public_key"], "live-key");
}

#[test]
fn disabled_poll_only_acknowledges_cleanup_until_a_fresh_registration() {
    use pmman_protocol::p2p::{encode, unix_ms, REGISTER};
    for mode in ["restart", "lost-heartbeat", "live-disable"] {
        let f = KernelFixture::new();
        let mut responses = Vec::new();
        if mode != "restart" {
            responses.extend([(200, json!({})), (200, active(&f, "old-key"))]);
        }
        if mode == "lost-heartbeat" {
            responses.push((503, json!({})));
        }
        if mode != "live-disable" {
            responses.push((401, json!({})));
        }
        // Even a stale reply that includes a grant must not activate anything
        // in a cleanup exchange or bypass registration after re-enabling.
        let mut cleanup = active(&f, "stale-key");
        cleanup["cleanup_only"] = json!(mode == "live-disable");
        cleanup["revoked_forward_ids"] = json!(["removed-forward"]);
        cleanup["port_forwards"] = json!([fixture_forward(false)]);
        responses.extend([
            (200, cleanup),
            (200, active(&f, "ignored-key")),
            (200, json!({})),
            (200, active(&f, "new-key")),
        ]);
        let requests = poll_with(&f, responses, |master| {
            if mode != "restart" {
                master.poll(&f.state, &f.relay).unwrap();
                assert_eq!(f.read("link-state").trim(), "up");
            }
            if mode == "lost-heartbeat" {
                assert!(master.poll(&f.state, &f.relay).is_err());
            }
            assert!(matches!(
                master.poll(&f.state, &f.relay).unwrap(),
                PollResult::CleanupOnly
            ));
            assert!(!master.registered());
            assert!(f
                .state
                .authorization
                .lock()
                .unwrap()
                .last_heartbeat
                .is_none());
            assert!(f.read("kernel").is_empty());
            assert_eq!(f.read("link-state").trim(), "down");
            assert!(!f.read("nft-log").contains("dnat to"));
            let register = encode(REGISTER, f.id, Uuid::nil(), unix_ms(), &[], "test-relay");
            assert!(f
                .relay
                .write()
                .unwrap()
                .handle(&register, "192.0.2.10:3000".parse().unwrap())
                .is_none());
            master.poll(&f.state, &f.relay).unwrap();
            assert!(master.registered());
            assert_eq!(f.read("link-state").trim(), "up");
            assert!(f.read("kernel").contains("new-key"));
        });
        let n = requests.len();
        assert_eq!(requests[n - 2].0, "/v1/nodes/register");
        let ack = &requests[n - 3];
        assert_eq!(ack.0, "/v1/nodes/test/heartbeat");
        assert_eq!(ack.1["released_forward_ids"], json!(["removed-forward"]));
        for (_, body) in &requests[n - 4..n - 2] {
            if body["cleanup_only"] == true {
                assert_eq!(body["cleanup_ok"], true);
                for key in [
                    "applied",
                    "errors",
                    "applied_port_forwards",
                    "port_forward_errors",
                ] {
                    assert_eq!(body[key], json!([]));
                }
            }
        }
        assert_eq!(ack.1["cleanup_only"], true);
        if mode != "live-disable" {
            assert_eq!(requests[n - 4].1["cleanup_only"], true);
            assert_eq!(requests[n - 4].1["released_forward_ids"], json!([]));
        }
    }
}

#[test]
fn rejected_credentials_or_failed_cleanup_cannot_confirm_or_install_grants() {
    let f = KernelFixture::new();
    fs::write(f.path.join("fail-nft"), "").unwrap();
    let requests = poll_with(
        &f,
        vec![(401, json!({})), (401, json!({})), (401, json!({}))],
        |master| {
            assert!(master
                .poll(&f.state, &f.relay)
                .err()
                .unwrap()
                .contains("cleanup incomplete"));
            fs::remove_file(f.path.join("fail-nft")).unwrap();
            assert!(master
                .poll(&f.state, &f.relay)
                .err()
                .unwrap()
                .contains("401"));
            assert!(!master.registered());
            assert_eq!(f.read("link-state").trim(), "down");
            assert!(f.read("kernel").is_empty());
        },
    );
    assert_eq!(requests[0].0, "/v1/nodes/register");
    assert_eq!(requests[1].0, "/v1/nodes/register");
    assert_eq!(requests[2].1["released_forward_ids"], json!([]));
}

#[test]
fn registration_can_consume_a_legacy_large_reply_without_requiring_the_echo() {
    let f = KernelFixture::new();
    let snapshot = active(&f, "live-key");
    let requests = poll_with(
        &f,
        vec![
            (
                200,
                json!({"network":{"ipv6_split_routes":["x".repeat(5*1024*1024)]}}),
            ),
            (200, snapshot),
        ],
        |master| {
            assert!(matches!(
                master.poll(&f.state, &f.relay).unwrap(),
                PollResult::Authorized { .. }
            ));
            assert!(master.registered());
        },
    );
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].0, "/v1/nodes/test/heartbeat");
}
