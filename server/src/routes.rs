//! HTTP application assembly and embedded admin/registration resources.
use super::*;

pub(super) async fn healthz(State(state): State<AppState>) -> Result<&'static str, StatusCode> {
    if let Some(database) = &state.database {
        database
            .ping()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    }
    Ok("ok")
}

pub(super) async fn release_version() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "product": "pmman-network-server",
        "version": option_env!("PMMAN_SERVER_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
    }))
}

pub(super) async fn admin_page() -> Response {
    admin_response("index.html")
}

pub(super) async fn admin_asset(Path(path): Path<String>) -> Response {
    admin_response(&path)
}

pub(super) fn admin_response(path: &str) -> Response {
    let Some(file) = ADMIN_ASSETS.get_file(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let content_type = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    };
    let cache = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        file.contents(),
    )
        .into_response()
}

pub(super) fn app(state: AppState) -> Router {
    let metrics = Arc::new(http::Metrics::new());
    Router::new()
        .route("/livez", get(|| async { "ok" }))
        .route("/v1/admin/metrics", get(http::metrics))
        .route(
            "/v1/admin/address-pools",
            get(address_pools::list).post(address_pools::create),
        )
        .route(
            "/v1/admin/address-pools/{id}",
            post(address_pools::edit).delete(address_pools::remove),
        )
        .route(
            "/v1/admin/address-pools/{id}/addresses",
            get(address_pools::addresses),
        )
        .route(
            "/v1/admin/address-pool-defaults",
            get(address_pools::list).post(address_pools::defaults),
        )
        .route(
            "/v1/admin/users/{username}/address-policy",
            get(address_pools::get_policy).post(address_pools::set_policy),
        )
        .route(
            "/v1/admin/settings/internal-routes",
            post(address_pools::save_routes),
        )
        .route("/healthz", get(healthz))
        .route("/v1/version", get(release_version))
        .route("/admin", get(admin_page))
        .route("/admin/", get(admin_page))
        .route("/admin/{*path}", get(admin_asset))
        .route("/v1/auth/login", post(login))
        .route("/register", get(invitations::public_page))
        .route("/register/", get(invitations::public_page))
        .route(
            "/v1/auth/register",
            post(invitations::register)
                .layer(DefaultBodyLimit::max(8 * 1024))
                .layer(axum::middleware::from_fn(invitations::rate_limit)),
        )
        .route(
            "/v1/client/invitations/policy",
            get(invitations::client_policy),
        )
        .route(
            "/v1/client/invitations",
            get(invitations::client_list)
                .post(invitations::client_create)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/v1/client/invitations/{id}/revoke",
            post(invitations::client_revoke),
        )
        .route(
            "/v1/client/invitation-registrations",
            get(invitations::client_registrations),
        )
        .route(
            "/v1/admin/invitations",
            get(invitations::admin_list).post(invitations::admin_create),
        )
        .route("/v1/admin/invitations/{id}", post(invitations::edit))
        .route(
            "/v1/admin/invitations/{id}/revoke",
            post(invitations::admin_revoke),
        )
        .route(
            "/v1/admin/invitation-registrations",
            get(invitations::admin_registrations),
        )
        .route(
            "/v1/admin/users/{username}/invitation-policy",
            get(invitations::admin_policy).post(invitations::save_policy),
        )
        .route("/v1/auth/logout", post(logout))
        .route("/v1/auth/password", post(change_password))
        .route("/v1/admin/diagnostics", get(diagnostic_admin::list))
        .route(
            "/v1/admin/diagnostics/{user_id}/{report_id}",
            get(diagnostic_admin::download),
        )
        .route(
            "/v1/client/diagnostics",
            post(diagnostic_admin::upload)
                .layer(DefaultBodyLimit::max(MAX_CLIENT_DIAGNOSTIC_BYTES)),
        )
        .route("/v1/client/nodes", get(list_client_nodes))
        .route("/v1/client/geosite", get(client_geosite_resource))
        .route("/v1/client/connections", post(client_connect))
        .route(
            "/v1/client/port-forwards/entries",
            get(list_client_forward_entries),
        )
        .route(
            "/v1/client/port-forwards/quota",
            get(get_client_forward_quota),
        )
        .route(
            "/v1/client/port-forwards",
            get(list_client_forwards).post(create_client_forward),
        )
        .route(
            "/v1/client/port-forwards/{id}",
            delete(delete_client_forward),
        )
        .route(
            "/v1/client/releases/{channel}/latest",
            get(client_release_latest),
        )
        .route(
            "/v1/client/releases/{channel}/{version}/download",
            get(client_release_download),
        )
        .route(
            "/v1/admin/client-releases/{channel}",
            get(list_admin_client_releases).post(create_admin_client_release),
        )
        .route(
            "/v1/admin/client-releases/{channel}/{version}",
            post(edit_admin_client_release).delete(delete_admin_client_release),
        )
        .route("/v1/nodes/register", post(register_node))
        .route("/v1/nodes/{node_id}/heartbeat", post(node_heartbeat))
        .route("/v1/nodes/{node_id}/resource", get(node_resource))
        .route("/v1/nodes/{node_id}/geosite", get(geosite_resource))
        .route(
            "/v1/admin/geosite",
            get(admin_geosite).post(save_admin_geosite),
        )
        .route("/v1/admin/devices", get(list_devices))
        .route("/v1/admin/nodes", get(list_nodes).post(enroll_node))
        .route("/v1/admin/nodes/{node_id}", post(update_node_settings))
        .route(
            "/v1/admin/nodes/{node_id}/entries",
            get(list_node_access_entries).post(create_node_access_entry),
        )
        .route(
            "/v1/admin/nodes/{node_id}/entries/{entry_id}",
            post(update_node_access_entry).delete(delete_node_access_entry),
        )
        .route(
            "/v1/admin/nodes/{node_id}/update",
            post(update_node_release),
        )
        .route(
            "/v1/admin/nodes/{node_id}/bird-config",
            get(admin_node_bird_config),
        )
        .route("/v1/admin/node-release", get(admin_node_release))
        .route("/v1/admin/nodes/{node_id}/cancel", post(cancel_enrollment))
        .route("/v1/admin/devices/{id}/revoke", post(admin_revoke))
        .route("/v1/admin/users", get(list_users).post(create_user))
        .route(
            "/v1/admin/users/{username}",
            delete(user_deletion::delete_user),
        )
        .route("/v1/admin/users/{username}/status", post(set_user_status))
        .route("/v1/admin/users/{username}/password", post(reset_password))
        .route(
            "/v1/admin/users/{username}/capabilities",
            post(set_user_capabilities),
        )
        .route(
            "/v1/admin/users/{username}/address-lease",
            post(set_user_address_lease),
        )
        .route(
            "/v1/admin/port-forward/entries",
            get(list_admin_forward_entries).post(save_admin_forward_entry),
        )
        .route(
            "/v1/admin/port-forward/entries/{id}",
            post(save_admin_forward_entry).delete(delete_admin_forward_entry),
        )
        .route(
            "/v1/admin/port-forward/allocations",
            get(list_admin_forward_allocations),
        )
        .route(
            "/v1/admin/port-forward/allocations/{id}/revoke",
            post(revoke_admin_forward),
        )
        .route(
            "/v1/admin/users/{username}/port-forward-policy",
            get(get_user_forward_policy).post(set_user_forward_policy),
        )
        .route(
            "/v1/admin/settings/address-pool",
            get(get_pool_settings).post(update_pool_settings),
        )
        .route("/v1/devices/register", post(register))
        .route("/v1/devices/{id}/config", get(get_config))
        .route("/v1/devices/{id}/heartbeat", post(heartbeat))
        .route("/v1/devices/{id}/p2p", post(p2p::advertise))
        .route("/v1/devices/{id}/revoke", post(revoke))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(axum::Extension(metrics.clone()))
        .layer(axum::middleware::from_fn_with_state(
            (state.clone(), metrics),
            http::observe,
        ))
        .with_state(state)
}
