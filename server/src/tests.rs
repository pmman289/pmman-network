use super::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

#[test]
fn password_hashes_are_salted_and_legacy_hashes_remain_verifiable() {
    let first = hash_password("correct horse battery staple");
    let second = hash_password("correct horse battery staple");
    assert_ne!(first, second);
    assert!(verify_password(&first, "correct horse battery staple").0);
    assert!(!verify_password(&first, "wrong password").0);
    assert_eq!(
        verify_password(
            &legacy_hash_password("correct horse battery staple"),
            "correct horse battery staple"
        ),
        (true, true)
    );
}

fn bird_test_node(route_table: Option<&str>, interface: Option<&str>) -> Node {
    Node {
        rate_limit: NodeRateLimit::default(),
        resource_version: None,
        desired_resource_version: None,
        node_id: "bird-test".into(),
        name: "BIRD test".into(),
        wireguard_endpoint: "node.example.com:51820".into(),
        probe_endpoint: "node.example.com:51840".into(),
        network: NodeNetworkConfig::default(),
        network_override: None,
        gateway_protocol: 0,
        gateway_transition: None,
        applied: Vec::new(),
        sync_errors: Vec::new(),
        applied_route_table: None,
        cleanup_ok: false,
        cleanup_only: false,
        port_forward_applied: Vec::new(),
        port_forward_errors: Vec::new(),
        region: None,
        server_public_key: String::new(),
        wireguard_interface: interface.map(str::to_owned),
        port_forward_snat_ipv4: None,
        route_table: route_table.map(str::to_owned),
        node_token: "test-token".into(),
        last_seen_at: DateTime::UNIX_EPOCH,
        enabled: true,
        connectable: true,
        registered: true,
        wireguard_endpoint_override: None,
        probe_endpoint_override: None,
        region_override: None,
        server_public_key_override: None,
    }
}

#[test]
fn bird_template_uses_node_interface_and_numeric_route_table() {
    let generated = node_bird_config(&bird_test_node(Some("52001"), Some("wgnetport")));
    assert!(generated.ready);
    assert!(generated.warnings.is_empty());
    assert!(generated
        .config
        .contains("define PMMAN_NETWORK_KERNEL_TABLE = 52001;"));
    assert!(generated
        .config
        .contains("define PMMAN_NETWORK_INTERFACE = \"wgnetport\";"));
    assert!(generated
        .config
        .contains("protocol direct pmman_network_direct"));
    assert!(generated
        .config
        .contains("protocol pipe pmman_network_pipe_v4"));
    assert!(generated
        .config
        .contains("protocol pipe pmman_network_pipe_v6"));
    assert!(!generated.config.contains("export all"));
}

#[test]
fn bird_template_warns_for_named_table_or_missing_interface() {
    let generated = node_bird_config(&bird_test_node(Some("ospf_return"), None));
    assert!(!generated.ready);
    assert_eq!(generated.warnings.len(), 2);
    assert!(
        generated.config.contains("replace the placeholder")
            || generated.config.contains("未完成模板")
    );
    assert!(generated
        .config
        .contains("define PMMAN_NETWORK_KERNEL_TABLE = 0;"));
    assert!(generated
        .config
        .contains("REPLACE_WITH_WIREGUARD_INTERFACE"));
}

#[test]
fn linux_interface_validation_rejects_shell_metacharacters() {
    assert!(validate_optional_linux_interface(Some("wgnetport")).is_ok());
    assert!(validate_optional_linux_interface(Some("wg;rm -rf")).is_err());
    assert!(validate_optional_linux_interface(Some("abcdefghijklmnop")).is_err());
}

fn test_users() -> HashMap<String, UserAccount> {
    static USERS: OnceLock<HashMap<String, UserAccount>> = OnceLock::new();
    USERS.get_or_init(build_test_users).clone()
}
fn build_test_users() -> HashMap<String, UserAccount> {
    let now = Utc::now();
    [
        (
            "admin".into(),
            UserAccount {
                user_id: "admin".into(),
                username: "admin".into(),
                password_hash: hash_password("adminpw"),
                role: "admin".into(),
                enabled: true,
                allow_ipv4_global: true,
                allow_ipv6_global: true,
                allow_ipv4_split: true,
                allow_ipv6_split: true,
                created_at: now,
                must_change_password: false,
                address_mode: default_address_mode(),
                reserved_ipv4: None,
                reserved_ipv6: None,
                leased_ipv4: None,
                leased_ipv6: None,
            },
        ),
        (
            "u1".into(),
            UserAccount {
                user_id: "u1".into(),
                username: "u1".into(),
                password_hash: hash_password("userpw"),
                role: "user".into(),
                enabled: true,
                allow_ipv4_global: false,
                allow_ipv6_global: false,
                allow_ipv4_split: false,
                allow_ipv6_split: false,
                created_at: now,
                must_change_password: false,
                address_mode: default_address_mode(),
                reserved_ipv4: None,
                reserved_ipv6: None,
                leased_ipv4: None,
                leased_ipv6: None,
            },
        ),
    ]
    .into_iter()
    .collect()
}

pub(crate) fn test_state() -> AppState {
    let state = AppState {
        database: None,
        address_pools: Arc::new(RwLock::new(None)),
        orphan_targets: Arc::default(),
        p2p: Arc::new(RwLock::new(HashMap::new())),
        devices: Arc::new(RwLock::new(HashMap::new())),
        users: Arc::new(RwLock::new(test_users())),
        user_store: None,
        settings_store: None,
        diagnostic_dir: None,
        port_forward_store: port_forward::PortForwardStore::memory().unwrap(),
        sessions: Arc::new(RwLock::new(HashMap::new())),
        pool: Arc::new(RwLock::new(
            AddressPool::from_cidrs("10.88.0.0/24", "fd88:1000::/64").unwrap(),
        )),
        internal_cidrs: Arc::new(RwLock::new(
            DEFAULT_INTERNAL_CIDRS
                .iter()
                .map(|route| (*route).to_string())
                .collect(),
        )),
        nodes: Arc::new(RwLock::new(
            [(
                "node-a".into(),
                pending_node(
                    NodeEnrollmentRequest {
                        node_id: "node-a".into(),
                        name: "Test node".into(),
                        region: Some("test".into()),
                        route_table: None,
                        network: NodeNetworkConfig::default(),
                        connectable: true,
                        wireguard_interface: None,
                    },
                    "node-secret".into(),
                )
                .unwrap(),
            )]
            .into_iter()
            .collect(),
        )),
        node_access_entries: Arc::new(RwLock::new(HashMap::new())),
        node_store: None,
        node_resource_dir: None,
        geosite_dir: None,
        client_release_dir: None,
        client_release_private_key: None,
        gateway: GatewayConfig {
            interface: None,
            server_public_key: "test-server-public-key".into(),
            endpoint: "127.0.0.1:51820".into(),
            wg_binary: "wg".into(),
        },
    };
    state
}

fn test_app() -> Router {
    app(test_state())
}

#[tokio::test]
async fn node_resource_is_bound_to_node_token_and_manifest() {
    let directory = env::temp_dir().join(format!("pmman-node-resource-{}", Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"test-node-binary";
    let sha256 = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let release = NodeRelease {
        version: "1.2.3-rc.4".into(),
        file_name: "pmman-node-1.2.3-rc.4".into(),
        sha256,
        size: bytes.len() as u64,
        published_at: Utc::now(),
    };
    fs::write(directory.join(&release.file_name), bytes).unwrap();
    fs::write(
        directory.join("manifest.json"),
        serde_json::to_vec(&release).unwrap(),
    )
    .unwrap();
    let mut state = test_state();
    state.node_resource_dir = Some(directory.clone());
    let router = app(state);
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/nodes/node-a/resource")
                .header("X-PMMAN-NODE-TOKEN", "node-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-pmman-node-version"], release.version);
    assert_eq!(response.headers()["x-pmman-node-sha256"], release.sha256);
    assert_eq!(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .as_ref(),
        bytes.as_slice()
    );
    let response = router
        .oneshot(
            Request::builder()
                .uri("/v1/nodes/node-a/resource")
                .header("X-PMMAN-NODE-TOKEN", "wrong-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let _ = fs::remove_dir_all(directory);
}

#[tokio::test]
async fn client_release_is_public_versioned_and_path_safe() {
    let directory = env::temp_dir().join(format!("pmman-client-release-{}", Uuid::new_v4()));
    let version_dir = directory.join("stable").join("0.2.0");
    fs::create_dir_all(&version_dir).unwrap();
    let bytes = b"lean-updater-installer";
    let sha256 = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let release = ClientReleaseManifest {
        product: "pmman-network-client".into(),
        channel: "stable".into(),
        platform: "windows".into(),
        arch: "x64".into(),
        version: "0.2.0".into(),
        min_supported_version: "0.0.1-alpha".into(),
        mandatory_after: None,
        installer_file: "0.2.0/installer.exe".into(),
        size: bytes.len() as u64,
        sha256: sha256.clone(),
        signature: "test-signature".into(),
        published_at: Utc::now().to_rfc3339(),
        release_notes: vec!["test".into()],
    };
    fs::write(version_dir.join("installer.exe"), bytes).unwrap();
    fs::write(
        directory.join("stable").join("manifest.json"),
        serde_json::to_vec(&release).unwrap(),
    )
    .unwrap();
    let mut state = test_state();
    state.client_release_dir = Some(directory.clone());
    let router = app(state);
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/client/releases/stable/latest?platform=windows&arch=x64")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let latest: ClientReleaseResponse = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(latest.available);
    assert_eq!(latest.manifest.unwrap().sha256, sha256);

    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/client/releases/stable/0.2.0/download")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .as_ref(),
        bytes.as_slice()
    );

    let response = router
        .oneshot(
            Request::builder()
                .uri("/v1/client/releases/stable/../secret/download")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(response.status(), StatusCode::OK);
    let _ = fs::remove_dir_all(directory);
}

#[tokio::test]
async fn admin_entry_and_embedded_assets_have_correct_cache_and_content_types() {
    let router = test_app();
    for uri in ["/admin", "/admin/"] {
        let response = router
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let html = std::str::from_utf8(&body).unwrap();
        assert!(html.contains("/admin/assets/"));
        assert!(!html.contains("localhost:"));
    }
    let asset = ADMIN_ASSETS
        .get_dir("assets")
        .unwrap()
        .files()
        .find(|file| {
            file.path()
                .extension()
                .is_some_and(|extension| extension == "js")
        })
        .unwrap();
    let uri = format!("/admin/{}", asset.path().to_str().unwrap());
    let response = router
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/javascript; charset=utf-8"
    );
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        response.headers()[header::X_CONTENT_TYPE_OPTIONS],
        "nosniff"
    );
}

#[tokio::test]
async fn missing_admin_assets_do_not_return_html_or_expose_project_files() {
    for uri in ["/admin/assets/missing.js", "/admin/../Cargo.toml"] {
        let response = test_app()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}

pub(crate) async fn login_token(app: &Router, username: &str, password: &str) -> String {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/auth/login")
        .header("content-type", "application/json")
        .body(Body::from(format!(
            "{{\"username\":\"{username}\",\"password\":\"{password}\"}}"
        )))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice::<LoginResponse>(&body)
        .unwrap()
        .token
}

#[tokio::test]
async fn failed_password_save_preserves_credentials_and_sessions() {
    let directory = env::temp_dir().join(format!("pmman-password-{}", Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let blocked = directory.join("blocked-parent");
    fs::write(&blocked, b"not a directory").unwrap();
    let mut state = test_state();
    state.user_store = Some(blocked.join("users.json"));
    let app = app(state.clone());
    let current = login_token(&app, "u1", "userpw").await;
    let other = login_token(&app, "u1", "userpw").await;
    let hash = state.users.read().unwrap()["u1"].password_hash.clone();
    let response = app
        .oneshot(json_post(
            "/v1/auth/password",
            &current,
            serde_json::json!({"current_password":"userpw", "new_password":"newpassword"}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(state.users.read().unwrap()["u1"].password_hash, hash);
    assert!(state.sessions.read().unwrap().contains_key(&other));
    assert_eq!(fs::read(blocked).unwrap(), b"not a directory");
    fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn logout_revokes_the_bearer_token_immediately() {
    let app = test_app();
    let token = login_token(&app, "u1", "userpw").await;

    let before = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/client/nodes")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(before.status(), StatusCode::OK);

    let logout = Request::builder()
        .method("POST")
        .uri("/v1/auth/logout")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(logout).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let after = app
        .oneshot(
            Request::builder()
                .uri("/v1/client/nodes")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn client_geosite_download_requires_a_valid_user_session() {
    let app = test_app();
    let anonymous = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/client/geosite")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let token = login_token(&app, "u1", "userpw").await;
    let authenticated = app
        .oneshot(
            Request::builder()
                .uri("/v1/client/geosite")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authenticated.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn admin_password_reset_revokes_the_target_users_old_token() {
    let app = test_app();
    let admin = login_token(&app, "admin", "adminpw").await;
    let old_user_token = login_token(&app, "u1", "userpw").await;

    let reset = json_post(
        "/v1/admin/users/u1/password",
        &admin,
        serde_json::json!({"password":"new-user-password"}),
    );
    assert_eq!(
        app.clone().oneshot(reset).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let old_session = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/client/nodes")
                .header("authorization", format!("Bearer {old_user_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(old_session.status(), StatusCode::UNAUTHORIZED);

    let new_token = login_token(&app, "u1", "new-user-password").await;
    let new_session = app
        .oneshot(
            Request::builder()
                .uri("/v1/client/nodes")
                .header("authorization", format!("Bearer {new_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(new_session.status(), StatusCode::OK);
}

async fn register(app: &Router, token: &str, public_key: &str) -> DeviceConfig {
    register_with_modes(app, token, public_key, "internal", "internal").await
}

async fn register_with_modes(
    app: &Router,
    token: &str,
    public_key: &str,
    ipv4_mode: &str,
    ipv6_mode: &str,
) -> DeviceConfig {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/devices/register")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(format!(
            "{{\"public_key\":\"{public_key}\",\"ipv4_mode\":\"{ipv4_mode}\",\"ipv6_mode\":\"{ipv6_mode}\"}}"
        )))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}

async fn register_node(app: &Router, node_id: &str, node_token: &str) {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/nodes/register")
        .header("content-type", "application/json")
        .header("x-pmman-node-token", node_token)
        .body(Body::from(format!(
            "{{\"node_id\":\"{node_id}\",\"name\":\"Test node\",\"probe_endpoint\":\"127.0.0.1:51840\",\"wireguard_endpoint\":\"127.0.0.1:51820\",\"region\":\"test\",\"server_public_key\":\"Egh8MitVQY/209St4o0Jg5/V7XtmNOWM/3B1zAVdPXQ=\"}}"
        )))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::OK
    );
    let request = Request::builder()
        .method("POST")
        .uri(format!("/v1/nodes/{node_id}/heartbeat"))
        .header("x-pmman-node-token", node_token)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn unauthenticated_registration_is_rejected() {
    let app = test_app();
    let request = Request::builder()
        .method("POST")
        .uri("/v1/devices/register")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"public_key":"k1"}"#))
        .unwrap();
    assert_eq!(
        app.oneshot(request).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn login_register_revoke_and_reuse_lease() {
    let app = test_app();
    let token = login_token(&app, "u1", "userpw").await;
    let first = register(&app, &token, "k1").await;
    assert_eq!(first.ipv4, "10.88.0.10/32");
    assert_eq!(first.ipv6, "fd88:1000::a/128");

    let revoke = Request::builder()
        .method("POST")
        .uri(format!("/v1/devices/{}/revoke", first.device_id))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(r#"{"public_key":"k1"}"#))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let second = register(&app, &token, "k2").await;
    assert_eq!(second.device_id, first.device_id);
    assert_eq!(second.ipv4, first.ipv4);
    assert_eq!(second.ipv6, first.ipv6);
    assert_eq!(second.config_version, 2);
}

#[tokio::test]
async fn crashed_client_lease_expires_in_node_snapshot_and_cannot_be_renewed_late() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let token = login_token(&app, "u1", "userpw").await;
    let original = register(&app, &token, "crashed-key").await;
    let now = Utc::now();
    {
        let mut devices = state.devices.write().unwrap();
        let device = devices.get_mut(&original.device_id).unwrap();
        device.node_id = "node-a".into();
        device.last_seen_at = now - Duration::seconds(CLIENT_AUTH_LEASE_SECONDS - 1);
    }
    expire_client_leases(&state, now).unwrap();
    assert_eq!(
        state.devices.read().unwrap()[&original.device_id].status,
        "active"
    );
    state
        .devices
        .write()
        .unwrap()
        .get_mut(&original.device_id)
        .unwrap()
        .last_seen_at = now - Duration::seconds(CLIENT_AUTH_LEASE_SECONDS);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/nodes/node-a/heartbeat")
                .header("x-pmman-node-token", "node-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let snapshot: NodeHeartbeatResponse = serde_json::from_slice(&body).unwrap();
    assert!(snapshot.active.is_empty());
    assert_eq!(snapshot.revoked[0].public_key, "crashed-key");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/v1/devices/{}/heartbeat", original.device_id))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    // This fixture reconnects through the legacy registration endpoint,
    // i.e. changes from node-a to another gateway. Expiry only revokes
    // authorization; it is not proof that node-a has removed its peer.
    let blocked = app
        .clone()
        .oneshot(json_post(
            "/v1/devices/register",
            &token,
            serde_json::json!({"public_key":"replacement-key"}),
        ))
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    let cleaned = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/nodes/node-a/heartbeat")
                .header("x-pmman-node-token", "node-secret")
                .body(Body::from(r#"{"cleanup_ok":true,"applied":[]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cleaned.status(), StatusCode::OK);
    let replacement = register(&app, &token, "replacement-key").await;
    assert_eq!(replacement.device_id, original.device_id);
    assert_eq!(replacement.ipv4, original.ipv4);
    assert_eq!(replacement.ipv6, original.ipv6);
    assert_eq!(replacement.config_version, original.config_version + 1);
}

#[tokio::test]
async fn mode_registration_requires_authorization_and_returns_modes() {
    let app = test_app();
    let user = login_token(&app, "u1", "userpw").await;
    let denied = Request::builder()
        .method("POST")
        .uri("/v1/devices/register")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {user}"))
        .body(Body::from(
            r#"{"public_key":"mode-denied","ipv4_mode":"global","ipv6_mode":"split"}"#,
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(denied).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    let admin = login_token(&app, "admin", "adminpw").await;
    let grant = Request::builder()
        .method("POST")
        .uri("/v1/admin/users/u1/capabilities")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {admin}"))
        .body(Body::from(
            r#"{"allow_ipv4_global":true,"allow_ipv6_global":true,"allow_ipv4_split":true,"allow_ipv6_split":true}"#,
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(grant).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let config = register_with_modes(&app, &user, "mode-allowed", "global", "split").await;
    assert_eq!(config.ipv4_mode, "global");
    assert_eq!(config.ipv6_mode, "split");
    assert!(config.dns_servers.is_empty());
    assert_eq!(config.routes, vec!["10.20.0.0/16", "fd20:1000::/48"]);
}

#[tokio::test]
async fn master_connection_waits_for_exact_node_install_ack_and_no_user_token_reaches_node() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let user = login_token(&app, "u1", "userpw").await;
    let public_key = "CESWYapyJVz0oRvKAfRmYvkyj0mAGOJTdOtQkM9JBWs=";
    let request = json_post(
        "/v1/client/connections",
        &user,
        serde_json::json!({"node_id":"node-a","public_key":public_key}),
    );
    let task = tokio::spawn(app.clone().oneshot(request));
    let device = loop {
        let lease = state.devices.read().unwrap().values().next().cloned();
        if let Some(lease) = lease {
            break lease;
        }
        tokio::task::yield_now().await;
    };
    let sync_request = |version| {
        Request::builder()
            .method("POST")
            .uri("/v1/nodes/node-a/heartbeat")
            .header("x-pmman-node-token", "node-secret")
            .body(Body::from(
                serde_json::json!({"applied":[{"device_id":device.device_id,
            "public_key":public_key,"config_version":version}]})
                .to_string(),
            ))
            .unwrap()
    };
    app.clone()
        .oneshot(sync_request(device.config_version + 1))
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(
        !task.is_finished(),
        "old/wrong acknowledgments must not release a config"
    );
    let response = app
        .clone()
        .oneshot(sync_request(device.config_version))
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let sync: NodeHeartbeatResponse = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(sync.active[0].config_version, device.config_version);
    let response = task.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let config: DeviceConfig = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(config.ipv4, "10.88.0.10/32");
    assert_eq!(config.endpoint, "127.0.0.1:51820");
    // Nodes authenticate only with their own token; user credentials alone
    // cannot read peer reconciliation, and removed proxy routes are gone.
    let request = json_post("/v1/nodes/node-a/heartbeat", &user, serde_json::json!({}));
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let old_proxy = json_post(
        "/v1/nodes/node-a/devices/register",
        &user,
        serde_json::json!({"public_key":public_key}),
    );
    assert_eq!(
        app.clone().oneshot(old_proxy).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let revoke = json_post(
        &format!("/v1/devices/{}/revoke", device.device_id),
        &user,
        serde_json::json!({"public_key":public_key}),
    );
    let revoke_task = tokio::spawn(app.clone().oneshot(revoke));
    loop {
        if state
            .devices
            .read()
            .unwrap()
            .get(&device.device_id)
            .unwrap()
            .status
            == "revoked"
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    let cleaned = Request::builder()
        .method("POST")
        .uri("/v1/nodes/node-a/heartbeat")
        .header("x-pmman-node-token", "node-secret")
        .body(Body::from(r#"{"applied":[],"cleanup_ok":true}"#))
        .unwrap();
    app.clone().oneshot(cleaned).await.unwrap();
    assert_eq!(
        revoke_task.await.unwrap().unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let response = app
        .oneshot(sync_request(device.config_version))
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let sync: NodeHeartbeatResponse = serde_json::from_slice(&bytes).unwrap();
    assert!(sync.active.is_empty());
    assert_eq!(sync.revoked[0].public_key, public_key);
}

#[tokio::test(start_paused = true)]
async fn missing_install_ack_times_out_and_revokes_lease() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let user = login_token(&app, "u1", "userpw").await;
    let response = app
        .oneshot(json_post(
            "/v1/client/connections",
            &user,
            serde_json::json!({
                "node_id":"node-a", "public_key":"CESWYapyJVz0oRvKAfRmYvkyj0mAGOJTdOtQkM9JBWs="
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        state
            .devices
            .read()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .status,
        "revoked"
    );
}

#[tokio::test]
async fn node_install_error_is_reported_and_failed_connection_is_revoked() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let user = login_token(&app, "u1", "userpw").await;
    let public_key = "CESWYapyJVz0oRvKAfRmYvkyj0mAGOJTdOtQkM9JBWs=";
    let task = tokio::spawn(app.clone().oneshot(json_post(
        "/v1/client/connections",
        &user,
        serde_json::json!({"node_id":"node-a","public_key":public_key}),
    )));
    let lease = loop {
        let lease = state.devices.read().unwrap().values().next().cloned();
        if let Some(lease) = lease {
            break lease;
        }
        tokio::task::yield_now().await;
    };
    let error = Request::builder()
        .method("POST")
        .uri("/v1/nodes/node-a/heartbeat")
        .header("x-pmman-node-token", "node-secret")
        .body(Body::from(
            serde_json::json!({
                "errors":[{"device_id":lease.device_id,"public_key":public_key,
                    "config_version":lease.config_version,"error":"return route install denied"}]
            })
            .to_string(),
        ))
        .unwrap();
    app.clone().oneshot(error).await.unwrap();
    let response = task.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(String::from_utf8(bytes.to_vec())
        .unwrap()
        .contains("return route install denied"));
    assert_eq!(
        state
            .devices
            .read()
            .unwrap()
            .get(&lease.device_id)
            .unwrap()
            .status,
        "revoked"
    );
}

#[test]
fn master_owns_route_and_dns_configuration_for_each_address_family() {
    let state = test_state();
    let mut node = state.nodes.read().unwrap().get("node-a").unwrap().clone();
    node.network = NodeNetworkConfig {
        ipv4_split_routes: Some(vec!["1.1.1.0/24".into()]),
        ipv6_split_routes: Some(vec!["2606:4700::/32".into()]),
        dns_servers: vec!["10.88.0.1".into(), "fd88:1000::1".into()],
        pmmandns_upstreams: vec!["1.1.1.1:53".into()],
        pmmandns_domestic_upstreams: vec!["114.114.114.114:53".into()],
        pmmandns_foreign_upstreams: vec!["1.1.1.1:53".into()],
        pmmandns_domestic_rules: vec!["cn.example".into()],
        pmmandns_foreign_rules: vec!["example.com".into()],
        pmmandns_default_group: "foreign".into(),
        pmmandns_rules: vec![pmman_protocol::dns::RouteRule {
            suffix: "special.example".into(),
            upstreams: vec!["8.8.8.8:53".into()],
        }],
        pmmandns_geosite: None,
        pmmandns_geosite_enabled: false,
        gateway_ipv4: Some("10.88.0.1/24".into()),
        gateway_ipv6: Some("fd88:1000::1/64".into()),
    };
    assert!(validate_node_network(&node.network).is_err());
    node.network.pmmandns_rules[0].upstreams = vec!["1.1.1.1".into()];
    assert!(validate_node_network(&node.network).is_ok());
    let device = Device {
        device_id: Uuid::new_v4(),
        user_id: "u1".into(),
        username: "u1".into(),
        public_key: "key".into(),
        node_id: "node-a".into(),
        legacy_peer: None,
        entry_id: None,
        split_route_source: None,
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88:1000::a".into(),
        ipv4_mode: "split".into(),
        ipv6_mode: "global".into(),
        status: "active".into(),
        config_version: 1,
        last_seen_at: Utc::now(),
        traffic: pmman_protocol::TrafficStats::default(),
        session_traffic: pmman_protocol::TrafficStats::default(),
    };
    let result = node_device_config(&node, config(&device, &gateway_for_node(&node))).unwrap();
    assert!(result.routes.contains(&"1.1.1.0/24".into()));
    assert!(result.routes.contains(&"::/1".into()));
    assert!(!result.routes.contains(&"2606:4700::/32".into()));
    assert_eq!(result.dns_servers, node.network.dns_servers);
    let dns_policy = result.dns_policy.as_ref().unwrap();
    assert_eq!(dns_policy.domestic_rules, vec!["cn.example"]);
    assert!(dns_policy.foreign_rules.contains(&"example.com".into()));
    assert!(dns_policy.foreign_rules.contains(&"special.example".into()));
    node.network.ipv4_split_routes = None;
    assert!(node_device_config(&node, config(&device, &gateway_for_node(&node))).is_err());
}

#[test]
fn built_in_split_capability_does_not_require_node_split_tables() {
    let state = test_state();
    let mut node = state.nodes.read().unwrap().get("node-a").unwrap().clone();
    node.network.ipv4_split_routes = None;
    node.network.ipv6_split_routes = None;
    let device = Device {
        device_id: Uuid::new_v4(),
        user_id: "u1".into(),
        username: "u1".into(),
        public_key: "key".into(),
        node_id: "node-a".into(),
        legacy_peer: None,
        entry_id: None,
        split_route_source: None,
        ipv4: "10.88.0.10".into(),
        ipv6: "fd88:1000::a".into(),
        ipv4_mode: "split".into(),
        ipv6_mode: "split".into(),
        status: "active".into(),
        config_version: 1,
        last_seen_at: Utc::now(),
        traffic: pmman_protocol::TrafficStats::default(),
        session_traffic: pmman_protocol::TrafficStats::default(),
    };
    let result = node_device_config_with_capability(
        &node,
        config(&device, &gateway_for_node(&node)),
        &DEFAULT_INTERNAL_CIDRS
            .iter()
            .map(|route| (*route).to_string())
            .collect::<Vec<_>>(),
        Some("client_builtin_v1"),
        None,
    )
    .unwrap();
    assert_eq!(
        result.split_route_source.as_deref(),
        Some("client_builtin_v1")
    );
    assert!(result
        .routes
        .iter()
        .all(|route| !route.starts_with("1.1.1.")));
    assert!(result
        .routes
        .iter()
        .all(|route| !route.starts_with("2606:")));
}

#[tokio::test]
async fn node_registration_reports_old_key_for_local_cleanup() {
    let app = test_app();
    register_node(&app, "node-a", "node-secret").await;
    let user = login_token(&app, "u1", "userpw").await;
    let first = register(&app, &user, "node-key-1").await;

    let revoke = Request::builder()
        .method("POST")
        .uri(format!("/v1/devices/{}/revoke", first.device_id))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {user}"))
        .body(Body::from(r#"{"public_key":"node-key-1"}"#))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let second = register(&app, &user, "node-key-2").await;
    assert_eq!(second.previous_public_key.as_deref(), Some("node-key-1"));
}

#[tokio::test]
async fn admin_can_manage_users_and_pool() {
    let app = test_app();
    let token = login_token(&app, "admin", "adminpw").await;
    let create = Request::builder()
        .method("POST")
        .uri("/v1/admin/users")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(
            r#"{"username":"new-user","password":"newpass","role":"user"}"#,
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(create).await.unwrap().status(),
        StatusCode::OK
    );

    let update = Request::builder()
        .method("POST")
        .uri("/v1/admin/settings/address-pool")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(
            r#"{"ipv4_pool":"10.99.0.0/30","ipv6_pool":"fd99:1000::/126","internal_cidrs":["10.20.0.0/16","172.16.30.0/24","fd20:1000::/48","10.20.0.0/16"]}"#,
        ))
        .unwrap();
    let response = app.clone().oneshot(update).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let settings: PoolSettings = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        settings.internal_cidrs,
        vec![
            "10.20.0.0/16".to_string(),
            "172.16.30.0/24".to_string(),
            "fd20:1000::/48".to_string()
        ]
    );
}

#[tokio::test]
async fn node_access_entries_are_independent_client_choices() {
    let state = test_state();
    let app = app(state.clone());
    let admin = login_token(&app, "admin", "adminpw").await;
    let user = login_token(&app, "u1", "userpw").await;
    {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("node-a").unwrap();
        node.registered = true;
        node.last_seen_at = Utc::now();
        node.wireguard_endpoint = "default.example:51820".into();
        node.probe_endpoint = "default.example:51840".into();
        node.server_public_key = "Egh8MitVQY/209St4o0Jg5/V7XtmNOWM/3B1zAVdPXQ=".into();
    }
    for (name, endpoint, probe, probe_mode, is_default) in [
        (
            "广州电信",
            "telecom.example:51820",
            "telecom.example:51840",
            "udp",
            true,
        ),
        (
            "广州联通",
            "unicom.example:51821",
            "unicom.example:51841",
            "icmp",
            false,
        ),
    ] {
        let response = app.clone().oneshot(json_post(
            "/v1/admin/nodes/node-a/entries", &admin,
            serde_json::json!({"name":name,"region":"中国广州","wireguard_endpoint":endpoint,"probe_endpoint":probe,"probe_mode":probe_mode,"enabled":true,"sort_order":0,"is_default":is_default}),
        )).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/client/nodes")
                .header("authorization", format!("Bearer {user}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let entries: Vec<ClientNodeEntrySummary> = serde_json::from_slice(&body).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries
        .iter()
        .all(|entry| entry.node_id != entry.physical_node_id));
    assert!(entries
        .iter()
        .any(|entry| entry.wireguard_endpoint == "telecom.example:51820"));
    assert!(entries
        .iter()
        .any(|entry| entry.wireguard_endpoint == "unicom.example:51821"));
    assert_eq!(
        entries
            .iter()
            .find(|entry| entry.wireguard_endpoint == "unicom.example:51821")
            .map(|entry| entry.probe_mode.as_str()),
        Some("icmp")
    );
}

#[tokio::test]
async fn bird_config_is_admin_only_and_contains_no_node_credentials() {
    let state = test_state();
    {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("node-a").unwrap();
        node.wireguard_interface = Some("wgnetport".into());
        node.route_table = Some("52001".into());
    }
    let app = app(state);
    let user_token = login_token(&app, "u1", "userpw").await;
    let forbidden = Request::builder()
        .uri("/v1/admin/nodes/node-a/bird-config")
        .header("authorization", format!("Bearer {user_token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(forbidden).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    let admin_token = login_token(&app, "admin", "adminpw").await;
    let allowed = Request::builder()
        .uri("/v1/admin/nodes/node-a/bird-config")
        .header("authorization", format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(allowed).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body_text = String::from_utf8(body.to_vec()).unwrap();
    assert!(body_text.contains("pmman_network_direct"));
    assert!(!body_text.contains("node-secret"));
    assert!(!body_text.contains("node_token"));
    assert!(!body_text.contains("DATABASE_URL"));
}

#[tokio::test]
async fn network_settings_survive_restart_and_partial_updates() {
    let directory = env::temp_dir().join(format!("pmman-settings-{}", Uuid::new_v4()));
    let mut state = test_state();
    state.settings_store = Some(directory.join("network-settings.json"));
    load_network_settings(&state).unwrap();
    let app = app(state.clone());
    let token = login_token(&app, "admin", "adminpw").await;
    let uri = "/v1/admin/settings/address-pool";
    let response = app
        .clone()
        .oneshot(json_post(
            uri,
            &token,
            serde_json::json!({
                "ipv4_pool":"172.29.60.5/24", "ipv6_pool":"fdab:12::/64",
                "internal_cidrs":["172.16.5.3/16","fdab:55::/48","172.16.0.0/16"]
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let saved: NetworkSettings =
        serde_json::from_slice(&fs::read(state.settings_store.as_ref().unwrap()).unwrap()).unwrap();
    assert_eq!(saved.ipv4_pool, "172.29.60.0/24");
    assert_eq!(saved.internal_cidrs, vec!["172.16.0.0/16", "fdab:55::/48"]);
    let mut restarted = test_state();
    restarted.settings_store = state.settings_store.clone();
    load_network_settings(&restarted).unwrap();
    assert_eq!(pool_settings(&restarted).ipv4_pool, saved.ipv4_pool);
    assert_eq!(pool_settings(&restarted).ipv6_pool, saved.ipv6_pool);
    assert_eq!(
        pool_settings(&restarted).internal_cidrs,
        saved.internal_cidrs
    );
    // Older callers without internal_cidrs must not reset custom routes.
    let response = app
        .clone()
        .oneshot(json_post(
            uri,
            &token,
            serde_json::json!({
                "ipv4_pool":"172.29.60.0/24", "ipv6_pool":"fdab:12::/64"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(pool_settings(&state).internal_cidrs, saved.internal_cidrs);
    let bytes = fs::read(state.settings_store.as_ref().unwrap()).unwrap();
    let response = app
        .oneshot(json_post(
            uri,
            &token,
            serde_json::json!({
                "ipv4_pool":"172.29.60.0/24", "ipv6_pool":"fdab:12::/64", "internal_cidrs":[]
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        fs::read(state.settings_store.as_ref().unwrap()).unwrap(),
        bytes
    );
    fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn failed_network_settings_save_keeps_memory_and_disk_unchanged() {
    let directory = env::temp_dir().join(format!("pmman-settings-{}", Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let blocked = directory.join("blocked-parent");
    fs::write(&blocked, b"not a directory").unwrap();
    let mut state = test_state();
    state.settings_store = Some(blocked.join("network-settings.json"));
    let app = app(state.clone());
    let token = login_token(&app, "admin", "adminpw").await;
    let before = pool_settings(&state);
    let response = app.oneshot(json_post("/v1/admin/settings/address-pool", &token, serde_json::json!({
        "ipv4_pool":"172.29.60.0/24", "ipv6_pool":"fdab:12::/64", "internal_cidrs":["172.16.0.0/16"]
    }))).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(pool_settings(&state).ipv4_pool, before.ipv4_pool);
    assert_eq!(pool_settings(&state).ipv6_pool, before.ipv6_pool);
    assert_eq!(pool_settings(&state).internal_cidrs, before.internal_cidrs);
    assert_eq!(fs::read(blocked).unwrap(), b"not a directory");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn invalid_network_settings_never_silently_reset_or_overwrite_storage() {
    let directory = env::temp_dir().join(format!("pmman-settings-{}", Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let mut state = test_state();
    state.settings_store = Some(directory.join("network-settings.json"));
    for invalid in [
        b"broken json".as_slice(),
        br#"{"ipv4_pool":"10.0.0.0/31","ipv6_pool":"fd00::/64","internal_cidrs":["10.0.0.0/8"]}"#
            .as_slice(),
        br#"{"ipv4_pool":"10.0.0.0/24","ipv6_pool":"fd00::/64","internal_cidrs":[]}"#.as_slice(),
    ] {
        fs::write(state.settings_store.as_ref().unwrap(), invalid).unwrap();
        assert!(load_network_settings(&state).is_err());
        assert_eq!(
            fs::read(state.settings_store.as_ref().unwrap()).unwrap(),
            invalid
        );
    }
    fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn admin_node_route_table_setting_survives_node_reregistration_and_is_synced() {
    let app = test_app();
    register_node(&app, "node-a", "node-secret").await;
    let admin = login_token(&app, "admin", "adminpw").await;
    let update = Request::builder()
        .method("POST")
        .uri("/v1/admin/nodes/node-a")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {admin}"))
        .body(Body::from(
            r#"{"route_table":"ospf_return","enabled":true}"#,
        ))
        .unwrap();
    let response = app.clone().oneshot(update).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let updated: NodeSummary = serde_json::from_slice(&body).unwrap();
    assert_eq!(updated.route_table.as_deref(), Some("ospf_return"));
    assert!(updated.enabled);

    register_node(&app, "node-a", "node-secret").await;
    let heartbeat = Request::builder()
        .method("POST")
        .uri("/v1/nodes/node-a/heartbeat")
        .header("x-pmman-node-token", "node-secret")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(heartbeat).await.unwrap();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let sync: NodeHeartbeatResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(sync.route_table.as_deref(), Some("ospf_return"));
}

#[tokio::test]
async fn admin_generates_missing_dns_defaults_and_rejects_incomplete_custom_groups() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let admin = login_token(&app, "admin", "adminpw").await;
    let response = app
        .clone()
        .oneshot(json_post(
            "/v1/admin/nodes/node-a",
            &admin,
            serde_json::json!({"enabled":true,"network":{
                "gateway_ipv4":"10.88.0.1/24", "dns_servers":["10.88.0.1"]
            }}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let before = node_network(state.nodes.read().unwrap().get("node-a").unwrap());
    assert_eq!(
        before.pmmandns_domestic_upstreams,
        vec!["223.5.5.5", "114.114.114.114"]
    );
    assert_eq!(
        before.pmmandns_foreign_upstreams,
        vec!["8.8.8.8", "1.1.1.1"]
    );
    let response = app
        .oneshot(json_post(
            "/v1/admin/nodes/node-a",
            &admin,
            serde_json::json!({"enabled":true,"network":{
                "gateway_ipv4":"10.88.0.1/24", "dns_servers":["10.88.0.1"],
                "pmmandns_domestic_upstreams":["192.0.2.53"]
            }}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(error["error"]
        .as_str()
        .unwrap()
        .contains("同时配置国内和国外上游"));
    assert_eq!(
        node_network(state.nodes.read().unwrap().get("node-a").unwrap()),
        before
    );
}

#[test]
fn legacy_gateway_dns_is_migrated_persistently_without_changing_custom_upstreams() {
    let mut state = test_state();
    let directory = env::temp_dir().join(format!("pmman-dns-migration-{}", Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    state.node_store = Some(directory.join("nodes.json"));
    let mut nodes = state.nodes.read().unwrap().clone();
    let node = nodes.get_mut("node-a").unwrap();
    node.network = NodeNetworkConfig {
        gateway_ipv4: Some("10.88.0.1/24".into()),
        dns_servers: vec!["10.88.0.1".into()],
        ..Default::default()
    };
    node.network_override = Some(node.network.clone());
    persist_nodes(&state, &nodes).unwrap();
    load_node_registry(&state).unwrap();
    let once = node_network(state.nodes.read().unwrap().get("node-a").unwrap());
    assert!(!once.pmmandns_domestic_upstreams.is_empty());
    let persisted: HashMap<String, Node> =
        serde_json::from_slice(&fs::read(state.node_store.as_ref().unwrap()).unwrap()).unwrap();
    assert_eq!(persisted["node-a"].network_override.as_ref(), Some(&once));
    load_node_registry(&state).unwrap();
    assert_eq!(
        node_network(state.nodes.read().unwrap().get("node-a").unwrap()),
        once
    );
    let mut nodes = state.nodes.read().unwrap().clone();
    let node = nodes.get_mut("node-a").unwrap();
    node.network_override
        .as_mut()
        .unwrap()
        .pmmandns_foreign_upstreams = vec!["192.0.2.53".into()];
    persist_nodes(&state, &nodes).unwrap();
    load_node_registry(&state).unwrap();
    assert_eq!(
        node_network(state.nodes.read().unwrap().get("node-a").unwrap()).pmmandns_foreign_upstreams,
        vec!["192.0.2.53"]
    );
    fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn admin_node_network_setting_survives_reregistration_and_is_returned() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let admin = login_token(&app, "admin", "adminpw").await;
    let network = serde_json::json!({
        "ipv4_split_routes": ["10.20.0.0/16"],
        "ipv6_split_routes": ["fd20:1000::/48"],
        "dns_servers": ["192.0.2.53", "2001:db8::53"],
        "gateway_ipv4": "192.0.2.1/24",
        "gateway_ipv6": "2001:db8::1/64"
    });
    let response = app
        .clone()
        .oneshot(json_post(
            "/v1/admin/nodes/node-a",
            &admin,
            serde_json::json!({
                "enabled": true,
                "network": network
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let summary: NodeSummary = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        summary.network.gateway_ipv4.as_deref(),
        Some("192.0.2.1/24")
    );
    assert_eq!(
        summary.network.dns_servers,
        vec!["192.0.2.53", "2001:db8::53"]
    );

    // A node may report its old local configuration during re-registration,
    // but the administrator-owned effective configuration must remain.
    register_node(&app, "node-a", "node-secret").await;
    let node = state.nodes.read().unwrap().get("node-a").unwrap().clone();
    assert_eq!(node.network.gateway_ipv6.as_deref(), Some("2001:db8::1/64"));
    assert_eq!(
        node.network_override,
        Some(NodeNetworkConfig {
            ipv4_split_routes: Some(vec!["10.20.0.0/16".into()]),
            ipv6_split_routes: Some(vec!["fd20:1000::/48".into()]),
            dns_servers: vec!["192.0.2.53".into(), "2001:db8::53".into()],
            pmmandns_upstreams: Vec::new(),
            pmmandns_domestic_upstreams: Vec::new(),
            pmmandns_foreign_upstreams: Vec::new(),
            pmmandns_domestic_rules: Vec::new(),
            pmmandns_foreign_rules: Vec::new(),
            pmmandns_default_group: String::new(),
            pmmandns_rules: Vec::new(),
            pmmandns_geosite: None,
            pmmandns_geosite_enabled: false,
            gateway_ipv4: Some("192.0.2.1/24".into()),
            gateway_ipv6: Some("2001:db8::1/64".into()),
        })
    );
}

#[tokio::test]
async fn node_settings_require_admin_and_validate_route_table() {
    let app = test_app();
    register_node(&app, "node-a", "node-secret").await;
    let user = login_token(&app, "u1", "userpw").await;
    let denied = Request::builder()
        .method("POST")
        .uri("/v1/admin/nodes/node-a")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {user}"))
        .body(Body::from(r#"{"route_table":"51820","enabled":true}"#))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(denied).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    let admin = login_token(&app, "admin", "adminpw").await;
    let invalid = Request::builder()
        .method("POST")
        .uri("/v1/admin/nodes/node-a")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {admin}"))
        .body(Body::from(
            r#"{"route_table":"51820;touch /tmp/x","enabled":true}"#,
        ))
        .unwrap();
    assert_eq!(
        app.oneshot(invalid).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn node_forward_snat_source_is_admin_configured_persisted_and_sent_to_node() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let admin = login_token(&app, "admin", "adminpw").await;
    let response = app
        .clone()
        .oneshot(json_post(
            "/v1/admin/nodes/node-a",
            &admin,
            serde_json::json!({
                "enabled": true,
                "port_forward_snat_ipv4": "172.20.60.97"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let summary: NodeSummary = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        summary.port_forward_snat_ipv4.as_deref(),
        Some("172.20.60.97")
    );

    register_node(&app, "node-a", "node-secret").await;
    assert_eq!(
        state.nodes.read().unwrap()["node-a"]
            .port_forward_snat_ipv4
            .as_deref(),
        Some("172.20.60.97")
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/nodes/node-a/heartbeat")
                .header("x-pmman-node-token", "node-secret")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let heartbeat: NodeHeartbeatResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        heartbeat.port_forward_snat_ipv4.as_deref(),
        Some("172.20.60.97")
    );

    let invalid = app
        .oneshot(json_post(
            "/v1/admin/nodes/node-a",
            &admin,
            serde_json::json!({
                "enabled": true,
                "port_forward_snat_ipv4": "2001:db8::1"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        state.nodes.read().unwrap()["node-a"]
            .port_forward_snat_ipv4
            .as_deref(),
        Some("172.20.60.97")
    );
}

#[tokio::test]
async fn node_rate_limit_is_validated_preserved_on_partial_updates_and_visible_to_clients() {
    let state = test_state();
    let app = app(state.clone());
    register_node(&app, "node-a", "node-secret").await;
    let admin = login_token(&app, "admin", "adminpw").await;
    let user = login_token(&app, "u1", "userpw").await;

    let update = json_post(
        "/v1/admin/nodes/node-a",
        &admin,
        serde_json::json!({
            "route_table": "51820",
            "enabled": true,
            "rate_limit": {"uploadMbps": 12, "downloadMbps": 34}
        }),
    );
    let response = app.clone().oneshot(update).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let summary: NodeSummary = serde_json::from_slice(&body).unwrap();
    assert_eq!(summary.rate_limit.upload_mbps, 12);
    assert_eq!(summary.rate_limit.download_mbps, 34);

    // A legacy caller that only changes routing must not erase the cap.
    let route_only = json_post(
        "/v1/admin/nodes/node-a",
        &admin,
        serde_json::json!({"route_table":"51821","enabled":true}),
    );
    let response = app.clone().oneshot(route_only).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let summary: NodeSummary = serde_json::from_slice(&body).unwrap();
    assert_eq!(summary.rate_limit.upload_mbps, 12);
    assert_eq!(summary.rate_limit.download_mbps, 34);

    let invalid = json_post(
        "/v1/admin/nodes/node-a",
        &admin,
        serde_json::json!({
            "route_table":"51821",
            "enabled":true,
            "rate_limit": {"uploadMbps": 100001, "downloadMbps": 0}
        }),
    );
    assert_eq!(
        app.clone().oneshot(invalid).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // Re-registration must retain the administrator's persisted setting.
    register_node(&app, "node-a", "node-secret").await;
    let node = state.nodes.read().unwrap().get("node-a").unwrap().clone();
    assert_eq!(node.rate_limit.upload_mbps, 12);
    assert_eq!(node.rate_limit.download_mbps, 34);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/client/nodes")
                .header("authorization", format!("Bearer {user}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let nodes: Vec<NodeSummary> = serde_json::from_slice(&body).unwrap();
    assert_eq!(nodes[0].rate_limit.upload_mbps, 12);
    assert_eq!(nodes[0].rate_limit.download_mbps, 34);
}

#[tokio::test]
async fn disabling_account_revokes_heartbeat_and_reenabling_reuses_lease() {
    let app = test_app();
    let admin = login_token(&app, "admin", "adminpw").await;
    let user = login_token(&app, "u1", "userpw").await;
    let first = register(&app, &user, "k1").await;

    let disable = Request::builder()
        .method("POST")
        .uri("/v1/admin/users/u1/status")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {admin}"))
        .body(Body::from(r#"{"enabled":false}"#))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(disable).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let heartbeat = Request::builder()
        .method("POST")
        .uri(format!("/v1/devices/{}/heartbeat", first.device_id))
        .header("authorization", format!("Bearer {user}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(heartbeat).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let enable = Request::builder()
        .method("POST")
        .uri("/v1/admin/users/u1/status")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {admin}"))
        .body(Body::from(r#"{"enabled":true}"#))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(enable).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    // Disabling the account invalidates its old bearer token; a real
    // client must authenticate again after an administrator re-enables it.
    let user = login_token(&app, "u1", "userpw").await;
    let second = register(&app, &user, "k2").await;
    assert_eq!(second.device_id, first.device_id);
    assert_eq!(second.ipv4, first.ipv4);
    assert_eq!(second.ipv6, first.ipv6);
}

#[tokio::test]
async fn address_pool_exhaustion_is_reported() {
    let app = test_app();
    let admin = login_token(&app, "admin", "adminpw").await;
    let update = Request::builder()
        .method("POST")
        .uri("/v1/admin/settings/address-pool")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {admin}"))
        .body(Body::from(
            r#"{"ipv4_pool":"10.99.0.0/30","ipv6_pool":"fd99:1000::/126"}"#,
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(update).await.unwrap().status(),
        StatusCode::OK
    );
    let user = login_token(&app, "u1", "userpw").await;
    assert_eq!(register(&app, &user, "k1").await.ipv4, "10.99.0.2/32");
    let admin_user = login_token(&app, "admin", "adminpw").await;
    let create = Request::builder()
        .method("POST")
        .uri("/v1/admin/users")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {admin_user}"))
        .body(Body::from(
            r#"{"username":"full-pool","password":"fullpass","role":"user"}"#,
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(create).await.unwrap().status(),
        StatusCode::OK
    );
    let full_user = login_token(&app, "full-pool", "fullpass").await;
    let request = Request::builder()
        .method("POST")
        .uri("/v1/devices/register")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {full_user}"))
        .body(Body::from(r#"{"public_key":"k3"}"#))
        .unwrap();
    assert_eq!(
        app.oneshot(request).await.unwrap().status(),
        StatusCode::BAD_GATEWAY
    );
}

#[tokio::test]
async fn admin_can_assign_reuse_and_change_a_fixed_address_lease() {
    let state = test_state();
    let app = app(state.clone());
    let admin = login_token(&app, "admin", "adminpw").await;
    let fixed = json_post(
        "/v1/admin/users/u1/address-lease",
        &admin,
        serde_json::json!({
            "address_mode":"fixed",
            "reserved_ipv4":"10.88.0.20",
            "reserved_ipv6":"fd88:1000::14"
        }),
    );
    let response = app.clone().oneshot(fixed).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let summary: UserSummary = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(summary.address_mode, "fixed");
    assert_eq!(summary.reserved_ipv4.as_deref(), Some("10.88.0.20"));
    assert_eq!(pool_settings(&state).allocated, 1);

    let user = login_token(&app, "u1", "userpw").await;
    let first = register(&app, &user, "fixed-key-1").await;
    assert_eq!(first.ipv4, "10.88.0.20/32");
    assert_eq!(first.ipv6, "fd88:1000::14/128");

    let create = json_post(
        "/v1/admin/users",
        &admin,
        serde_json::json!({"username":"automatic-user","password":"automatic-pass","role":"user"}),
    );
    assert_eq!(
        app.clone().oneshot(create).await.unwrap().status(),
        StatusCode::OK
    );
    let automatic = login_token(&app, "automatic-user", "automatic-pass").await;
    let automatic_config = register(&app, &automatic, "automatic-key").await;
    assert_eq!(automatic_config.ipv4, "10.88.0.10/32");

    let online_change = json_post(
        "/v1/admin/users/u1/address-lease",
        &admin,
        serde_json::json!({
            "address_mode":"fixed",
            "reserved_ipv4":"10.88.0.21",
            "reserved_ipv6":"fd88:1000::15"
        }),
    );
    assert_eq!(
        app.clone().oneshot(online_change).await.unwrap().status(),
        StatusCode::CONFLICT
    );

    let revoke = json_post(
        &format!("/v1/devices/{}/revoke", first.device_id),
        &user,
        serde_json::json!({"public_key":"fixed-key-1"}),
    );
    assert_eq!(
        app.clone().oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let offline_change = json_post(
        "/v1/admin/users/u1/address-lease",
        &admin,
        serde_json::json!({
            "address_mode":"fixed",
            "reserved_ipv4":"10.88.0.21",
            "reserved_ipv6":"fd88:1000::15"
        }),
    );
    assert_eq!(
        app.clone().oneshot(offline_change).await.unwrap().status(),
        StatusCode::OK
    );
    let second = register(&app, &user, "fixed-key-2").await;
    assert_eq!(second.device_id, first.device_id);
    assert_eq!(second.ipv4, "10.88.0.21/32");
    assert_eq!(second.ipv6, "fd88:1000::15/128");
    assert_eq!(second.config_version, first.config_version + 2);
}

#[tokio::test]
async fn fixed_lease_rejects_reserved_addresses_conflicts_and_pool_shrink() {
    let app = test_app();
    let admin = login_token(&app, "admin", "adminpw").await;
    for (ipv4, ipv6) in [("10.88.0.0", "fd88:1000::"), ("10.88.0.1", "fd88:1000::1")] {
        let response = app
            .clone()
            .oneshot(json_post(
                "/v1/admin/users/u1/address-lease",
                &admin,
                serde_json::json!({"address_mode":"fixed","reserved_ipv4":ipv4,"reserved_ipv6":ipv6}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let mismatch = app
        .clone()
        .oneshot(json_post(
            "/v1/admin/users/u1/address-lease",
            &admin,
            serde_json::json!({"address_mode":"fixed","reserved_ipv4":"10.88.0.20","reserved_ipv6":"fd89:1000::15"}),
        ))
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::OK);

    let first = app
        .clone()
        .oneshot(json_post(
            "/v1/admin/users/u1/address-lease",
            &admin,
            serde_json::json!({"address_mode":"fixed","reserved_ipv4":"10.88.0.20","reserved_ipv6":"fd88:1000::14"}),
        ))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let create = json_post(
        "/v1/admin/users",
        &admin,
        serde_json::json!({"username":"conflict-user","password":"conflict-pass","role":"user"}),
    );
    assert_eq!(
        app.clone().oneshot(create).await.unwrap().status(),
        StatusCode::OK
    );
    let conflict = app.clone()
        .oneshot(json_post(
            "/v1/admin/users/conflict-user/address-lease",
            &admin,
            serde_json::json!({"address_mode":"fixed","reserved_ipv4":"10.88.0.20","reserved_ipv6":"fd88:1000::14"}),
        ))
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);

    let create = json_post(
        "/v1/admin/users",
        &admin,
        serde_json::json!({"username":"outside-user","password":"outside-pass","role":"user"}),
    );
    assert_eq!(
        app.clone().oneshot(create).await.unwrap().status(),
        StatusCode::OK
    );
    let outside = json_post(
        "/v1/admin/users/outside-user/address-lease",
        &admin,
        serde_json::json!({"address_mode":"fixed","reserved_ipv4":"192.0.2.20","reserved_ipv6":"2001:db8::20"}),
    );
    assert_eq!(
        app.clone().oneshot(outside).await.unwrap().status(),
        StatusCode::OK
    );
    let outside_token = login_token(&app, "outside-user", "outside-pass").await;
    let outside_device = register(&app, &outside_token, "outside-key").await;
    assert_eq!(outside_device.ipv4, "192.0.2.20/32");
    assert_eq!(outside_device.ipv6, "2001:db8::20/128");
    let pool_update = json_post(
        "/v1/admin/settings/address-pool",
        &admin,
        serde_json::json!({"ipv4_pool":"10.99.0.0/30","ipv6_pool":"fd99:1000::/126"}),
    );
    assert_eq!(
        app.clone().oneshot(pool_update).await.unwrap().status(),
        StatusCode::OK
    );

    let shrink = test_app();
    let admin = login_token(&shrink, "admin", "adminpw").await;
    let user = login_token(&shrink, "u1", "userpw").await;
    let automatic = register(&shrink, &user, "automatic-key").await;
    let revoke = json_post(
        &format!("/v1/devices/{}/revoke", automatic.device_id),
        &user,
        serde_json::json!({"public_key":"automatic-key"}),
    );
    assert_eq!(
        shrink.clone().oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let pool = json_post(
        "/v1/admin/settings/address-pool",
        &admin,
        serde_json::json!({"ipv4_pool":"10.99.0.0/30","ipv6_pool":"fd99:1000::/126"}),
    );
    assert_eq!(
        shrink.clone().oneshot(pool).await.unwrap().status(),
        StatusCode::OK
    );
    let moved = register(&shrink, &user, "automatic-key-2").await;
    assert_eq!(moved.ipv4, "10.99.0.2/32");
}

#[tokio::test]
async fn address_lease_and_automatic_assignment_survive_user_store_reload() {
    let directory = env::temp_dir().join(format!("pmman-address-lease-{}", Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let user_store = directory.join("users.json");
    let mut state = test_state();
    state.user_store = Some(user_store.clone());
    persist_users(&state, &state.users.read().unwrap()).unwrap();
    let app = app(state.clone());
    let admin = login_token(&app, "admin", "adminpw").await;
    let user = login_token(&app, "u1", "userpw").await;
    let assigned = register(&app, &user, "persisted-key").await;
    let fixed = json_post(
        "/v1/admin/users/u1/address-lease",
        &admin,
        serde_json::json!({"address_mode":"fixed","reserved_ipv4":"10.88.0.20","reserved_ipv6":"fd88:1000::14"}),
    );
    assert_eq!(
        app.clone().oneshot(fixed).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    // The client is active, so first revoke it; the automatic lease is
    // then converted to a fixed reservation and written atomically.
    let revoke = json_post(
        &format!("/v1/devices/{}/revoke", assigned.device_id),
        &user,
        serde_json::json!({"public_key":"persisted-key"}),
    );
    assert_eq!(
        app.clone().oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let fixed = json_post(
        "/v1/admin/users/u1/address-lease",
        &admin,
        serde_json::json!({"address_mode":"fixed","reserved_ipv4":"10.88.0.20","reserved_ipv6":"fd88:1000::14"}),
    );
    assert_eq!(
        app.clone().oneshot(fixed).await.unwrap().status(),
        StatusCode::OK
    );
    let stored: HashMap<String, UserAccount> =
        serde_json::from_slice(&fs::read(&user_store).unwrap()).unwrap();
    assert_eq!(stored["u1"].reserved_ipv4.as_deref(), Some("10.88.0.20"));
    state.users.write().unwrap().clear();
    load_user_registry(&state).unwrap();
    assert_eq!(state.users.read().unwrap()["u1"].address_mode, "fixed");
    assert_eq!(
        state.users.read().unwrap()["u1"].leased_ipv4.as_deref(),
        Some("10.88.0.20")
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn allocator_excludes_reserved_addresses_even_at_exhaustion() {
    for (v4, v6, count) in [
        ("10.88.0.5/24", "fd88:1000::/64", 253),
        ("10.99.0.0/30", "fd99::/126", 1),
        ("0.0.0.0/0", "::/0", 4_294_967_293),
    ] {
        let pool = AddressPool::from_cidrs(v4, v6).unwrap();
        assert_eq!(pool.capacity(), count);
        let mut used = HashSet::new();
        for offset in [
            0,
            1,
            pool.total_addresses() - 1,
            pool.total_addresses(),
            u64::MAX,
        ] {
            assert!(pool.address_at(offset, &used).is_none());
        }
        assert!(!pool.contains(
            &Ipv4Addr::from(pool.ipv4_network).to_string(),
            &Ipv6Addr::from(pool.ipv6_network).to_string()
        ));
        if count > 1000 {
            continue;
        }
        while let Some((ipv4, ipv6)) = pool.allocate(&used) {
            assert!(pool.contains(&ipv4, &ipv6));
            assert!(used.insert(u32::from(ipv4.parse::<Ipv4Addr>().unwrap())));
        }
        assert_eq!(used.len() as u64, count);
        assert!(!used.contains(&pool.ipv4_network));
        assert!(!used.contains(&(pool.ipv4_network + 1)));
        assert!(!used.contains(&(pool.ipv4_network + pool.total_addresses() as u32 - 1)));
    }
    assert!(AddressPool::from_cidrs("10.0.0.0/31", "fd00::/64").is_err());
    assert!(AddressPool::from_cidrs("10.0.0.1/32", "fd00::/64").is_err());
    assert!(AddressPool::from_cidrs("10.0.0.0/24", "fd00::/126").is_err());
    let pool = AddressPool::from_cidrs("10.0.0.0/24", "fd00::/64").unwrap();
    for (v4, v6) in [
        ("10.0.0.0", "fd00::"),
        ("10.0.0.1", "fd00::1"),
        ("10.0.0.255", "fd00::ff"),
    ] {
        assert!(!pool.contains(v4, v6));
    }
    assert!(pool.contains("10.0.0.2", "fd00::3"));
}

fn json_post(path: &str, token: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn onboarding_requires_admin_and_binds_credentials_to_one_node() {
    let state = test_state();
    let app = app(state.clone());
    let user = login_token(&app, "u1", "userpw").await;
    let admin = login_token(&app, "admin", "adminpw").await;
    let body = serde_json::json!({"node_id":"new-node", "name":"New node", "route_table":"51832"});
    assert_eq!(
        app.clone()
            .oneshot(json_post("/v1/admin/nodes", &user, body.clone()))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let response = app
        .clone()
        .oneshot(json_post("/v1/admin/nodes", &admin, body.clone()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let enrolled: NodeEnrollmentResponse = serde_json::from_slice(&bytes).unwrap();
    assert!(!enrolled.node.registered && !enrolled.node.healthy);
    assert_eq!(enrolled.node_token.len(), 64);
    assert_eq!(
        app.clone()
            .oneshot(json_post("/v1/admin/nodes", &admin, body))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let register = |id: &str, token: &str| {
        Request::builder().method("POST").uri("/v1/nodes/register")
        .header("content-type", "application/json").header("x-pmman-node-token", token)
        .body(Body::from(serde_json::json!({"node_id":id,"name":"Ignored", "probe_endpoint":"node.example.com:51840", "wireguard_endpoint":"node.example.com:51820", "server_public_key":"Egh8MitVQY/209St4o0Jg5/V7XtmNOWM/3B1zAVdPXQ="}).to_string())).unwrap()
    };
    assert_eq!(
        app.clone()
            .oneshot(register("other-node", &enrolled.node_token))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.clone()
            .oneshot(register("new-node", "wrong-token"))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.clone()
            .oneshot(register("new-node", &enrolled.node_token))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let node = state.nodes.read().unwrap().get("new-node").unwrap().clone();
    assert!(node.registered && !node_is_healthy(&node));
    let heartbeat = Request::builder()
        .method("POST")
        .uri("/v1/nodes/new-node/heartbeat")
        .header("x-pmman-node-token", &enrolled.node_token)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(heartbeat).await.unwrap().status(),
        StatusCode::OK
    );
    assert!(node_is_healthy(
        state.nodes.read().unwrap().get("new-node").unwrap()
    ));
    assert_eq!(node.name, "New node");
    assert_eq!(node.route_table.as_deref(), Some("51832"));
    let response = app
        .clone()
        .oneshot(json_post(
            "/v1/admin/nodes/new-node/cancel",
            &admin,
            serde_json::json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/admin/nodes")
                .header("authorization", format!("Bearer {admin}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(!String::from_utf8(bytes.to_vec())
        .unwrap()
        .contains(&enrolled.node_token));
    assert_eq!(
        app.clone()
            .oneshot(json_post(
                "/v1/admin/nodes/node-a/cancel",
                &admin,
                serde_json::json!({})
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.oneshot(register("node-a", "node-secret"))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[test]
fn onboarding_validation_and_storage_survive_restart() {
    assert!(!valid_node_id("../node"));
    assert!(valid_wireguard_endpoint("[2001:db8::1]:51820"));
    assert!(!valid_wireguard_endpoint("host:65536"));
    assert!(!valid_wireguard_key(&"中".repeat(14)));
    let mut state = test_state();
    let directory = env::temp_dir().join(format!("pmman-node-test-{}", Uuid::new_v4()));
    fs::create_dir(&directory).unwrap();
    let path = directory.join("nodes.json");
    state.node_store = Some(path.clone());
    persist_nodes(&state, &state.nodes.read().unwrap()).unwrap();
    state.nodes.write().unwrap().clear();
    load_node_registry(&state).unwrap();
    let nodes = state.nodes.read().unwrap();
    let pending = nodes.get("node-a").unwrap();
    assert_eq!(pending.node_token, "node-secret");
    assert!(!node_is_healthy(pending));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    fs::remove_file(path).unwrap();
    fs::remove_dir(directory).unwrap();
}

#[tokio::test]
async fn reserved_revoked_lease_is_reallocated_and_capacity_matches() {
    let state = test_state();
    let app = app(state.clone());
    let user = login_token(&app, "u1", "userpw").await;
    let first = register(&app, &user, "k1").await;
    {
        let mut devices = state.devices.write().unwrap();
        let lease = devices.get_mut(&first.device_id).unwrap();
        lease.ipv4 = "10.88.0.255".into();
        lease.ipv6 = "fd88:1000::ff".into();
        lease.status = "revoked".into();
    }
    let next = register(&app, &user, "k2").await;
    assert_eq!(next.device_id, first.device_id);
    assert_eq!(next.ipv4, "10.88.0.10/32");
    let metrics = pool_settings(&state);
    assert_eq!(
        (metrics.capacity, metrics.allocated, metrics.available),
        (253, 1, 252)
    );
}

#[tokio::test]
async fn p2p_directory_binds_owner_key_and_revokes_disabled_accounts() {
    use pmman_protocol::p2p::{Directory, RelayPeer};
    let state = test_state();
    {
        let mut nodes = state.nodes.write().unwrap();
        let node = nodes.get_mut("node-a").unwrap();
        node.registered = true;
        node.last_seen_at = Utc::now();
        // Production nodes advertise DNS names rather than literal IPs.
        // The P2P directory must resolve this before serializing its
        // concrete relay SocketAddr.
        node.probe_endpoint = "localhost:51840".into();
    }
    let app = app(state.clone());
    let a = login_token(&app, "u1", "userpw").await;
    let b = login_token(&app, "admin", "adminpw").await;
    let da = register(&app, &a, "a-key").await;
    let db = register(&app, &b, "b-key").await;
    let ad = |id, key, enabled| serde_json::json!({"public_key":key,"enabled":enabled,"candidates":["192.0.2.20:3000"],"ignored_id":id});
    let uri = |id| format!("/v1/devices/{id}/p2p");
    assert_eq!(
        app.clone()
            .oneshot(json_post(
                &uri(da.device_id),
                &b,
                ad(da.device_id, "a-key", true)
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.clone()
            .oneshot(json_post(
                &uri(da.device_id),
                &a,
                ad(da.device_id, "wrong", true)
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let response = app
        .clone()
        .oneshot(json_post(
            &uri(da.device_id),
            &a,
            ad(da.device_id, "a-key", true),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let first: Directory = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(first.peers.is_empty());
    assert_eq!(first.relay_endpoint.port(), 51840);
    assert!(first.relay_endpoint.ip().is_ipv4());
    let response = app
        .clone()
        .oneshot(json_post(
            &uri(db.device_id),
            &b,
            ad(db.device_id, "b-key", false),
        ))
        .await
        .unwrap();
    let second: Directory = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(second.peers.len(), 1);
    let response = app
        .clone()
        .oneshot(json_post(
            &uri(da.device_id),
            &a,
            ad(da.device_id, "a-key", true),
        ))
        .await
        .unwrap();
    let third: Directory = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(third.peers[0].secret, second.peers[0].secret);
    assert!(!third.peers[0].enabled);
    let leases: Vec<RelayPeer> = p2p::relay_peers(&state);
    assert_eq!(leases.len(), 2);
    state
        .users
        .write()
        .unwrap()
        .get_mut("admin")
        .unwrap()
        .enabled = false;
    assert_eq!(p2p::relay_peers(&state).len(), 1);
    state
        .devices
        .write()
        .unwrap()
        .get_mut(&da.device_id)
        .unwrap()
        .public_key = "rotated".into();
    assert!(p2p::relay_peers(&state).is_empty());
}
