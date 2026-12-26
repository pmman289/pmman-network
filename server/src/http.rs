//! Transport limits and safe request telemetry. Only registered route
//! templates are logged. Headers, paths, query strings and bodies stay private.
use super::*;
use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    Extension,
};
use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::{Duration as StdDuration, Instant},
};
use tokio::sync::Semaphore;

const MIB: usize = 1024 * 1024;

#[derive(Default)]
struct LoginWindow {
    since: Option<Instant>,
    counts: HashMap<IpAddr, u32>,
    total: u32,
}
impl LoginWindow {
    fn allow(&mut self, ip: IpAddr) -> bool {
        if self
            .since
            .is_none_or(|t| t.elapsed() >= StdDuration::from_secs(60))
        {
            *self = Self {
                since: Some(Instant::now()),
                ..Default::default()
            };
        }
        if self.total >= 300 || self.counts.get(&ip).copied().unwrap_or_default() >= 30 {
            return false;
        }
        *self.counts.entry(ip).or_default() += 1;
        self.total += 1;
        true
    }
}

pub(super) struct Metrics {
    started: Instant,
    completed: AtomicU64,
    pending: AtomicU64,
    client_errors: AtomicU64,
    server_errors: AtomicU64,
    limited: AtomicU64,
    latency_ms: AtomicU64,
    logins: Mutex<LoginWindow>,
    uploads: Arc<Semaphore>,
    files: Arc<Semaphore>,
}

impl Metrics {
    pub(super) fn new() -> Self {
        Self {
            started: Instant::now(),
            completed: AtomicU64::default(),
            pending: AtomicU64::default(),
            client_errors: AtomicU64::default(),
            server_errors: AtomicU64::default(),
            limited: AtomicU64::default(),
            latency_ms: AtomicU64::default(),
            logins: Mutex::new(LoginWindow::default()),
            uploads: Arc::new(Semaphore::new(2)),
            files: Arc::new(Semaphore::new(8)),
        }
    }
}

struct InFlight<'a>(&'a AtomicU64);
impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

pub(super) async fn metrics(
    State(state): State<AppState>,
    headers: HeaderMap,
    Extension(counters): Extension<Arc<Metrics>>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    require_admin(&state, &headers)?;
    Ok(Json(serde_json::json!({
        "uptime_seconds":counters.started.elapsed().as_secs(),
        "requests_total":counters.completed.load(Relaxed),
        "requests_in_flight":counters.pending.load(Relaxed),
        "responses_4xx":counters.client_errors.load(Relaxed),
        "responses_5xx":counters.server_errors.load(Relaxed),
        "rate_limited_total":counters.limited.load(Relaxed),
        "latency_ms_total":counters.latency_ms.load(Relaxed),
        "database_schema_version":db::SCHEMA_VERSION,
        "database_healthy":state.database.as_ref().is_some_and(|db|db.ping().is_ok()),
    })))
}

fn error(status: StatusCode) -> Response {
    let message = match status {
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => "请求参数无效，请检查格式",
        StatusCode::FORBIDDEN => "当前账户没有操作权限",
        StatusCode::UNAUTHORIZED => "凭据无效或会话已过期",
        StatusCode::CONFLICT => "资源状态已变化，请刷新后重试",
        StatusCode::NOT_FOUND => "请求的资源不存在",
        StatusCode::METHOD_NOT_ALLOWED => "请求方法不受支持",
        StatusCode::PAYLOAD_TOO_LARGE => "请求内容过大",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "请求内容类型不受支持",
        StatusCode::REQUEST_TIMEOUT => "读取请求超时",
        StatusCode::TOO_MANY_REQUESTS => "请求过于频繁，请稍后再试",
        StatusCode::SERVICE_UNAVAILABLE => "服务暂时不可用，请稍后重试",
        _ => "请求处理失败",
    };
    (
        status,
        Json(ErrorResponse {
            error: message.to_owned(),
        }),
    )
        .into_response()
}

fn upload(route: &str) -> bool {
    route.starts_with("/v1/admin/client-releases/") || route == "/v1/admin/geosite"
}

fn body_limit(route: &str) -> usize {
    match route {
        "/v1/auth/login" | "/v1/auth/password" | "/v1/auth/register" | "/v1/client/invitations" => {
            8192
        }
        "/v1/devices/{id}/heartbeat" => 4096,
        "/v1/client/diagnostics" => MAX_CLIENT_DIAGNOSTIC_BYTES,
        "/v1/nodes/register"
        | "/v1/nodes/{node_id}/heartbeat"
        | "/v1/admin/nodes"
        | "/v1/admin/nodes/{node_id}" => pmman_protocol::control::MAX_NODE_CONFIG_BYTES,
        _ if upload(route) => 65 * MIB,
        _ => 2 * MIB,
    }
}

async fn dispatch(
    state: &AppState,
    counters: &Metrics,
    route: &str,
    request: Request,
    next: Next,
) -> Response {
    if route.starts_with("/v1/admin/") {
        if let Err(status) = require_admin(state, request.headers()) {
            return error(status);
        }
    }
    if route == "/v1/auth/login"
        && !counters
            .logins
            .lock()
            .expect("login limiter poisoned")
            .allow(invitations::source_ip(&request))
    {
        let mut response = error(StatusCode::TOO_MANY_REQUESTS);
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, header::HeaderValue::from_static("60"));
        return response;
    }
    let post = request.method() == axum::http::Method::POST;
    let upload_slot = if post && upload(route) {
        let Ok(slot) = counters.uploads.clone().try_acquire_owned() else {
            return error(StatusCode::SERVICE_UNAVAILABLE);
        };
        Some(slot)
    } else {
        None
    };
    // Only impose a read deadline on the request body. Timing out an in-flight
    // database mutation would hide its actual commit result from the caller.
    let request = if post {
        let (parts, body) = request.into_parts();
        let seconds = if upload(route) { 120 } else { 20 };
        let bytes = match tokio::time::timeout(
            StdDuration::from_secs(seconds),
            axum::body::to_bytes(body, body_limit(route)),
        )
        .await
        {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return error(StatusCode::PAYLOAD_TOO_LARGE),
            Err(_) => return error(StatusCode::REQUEST_TIMEOUT),
        };
        Request::from_parts(parts, Body::from(bytes))
    } else {
        request
    };
    let files = upload(route)
        || route.starts_with("/v1/client/releases/")
        || route.ends_with("/geosite")
        || route.ends_with("/resource")
        || route.contains("/diagnostics")
        || route.ends_with("/node-release");
    if files {
        // File handlers verify digests and signatures and atomically replace
        // generation pointers. Keep those blocking operations off HTTP workers.
        let Ok(file_slot) = counters.files.clone().try_acquire_owned() else {
            return error(StatusCode::SERVICE_UNAVAILABLE);
        };
        let runtime = tokio::runtime::Handle::current();
        return tokio::task::spawn_blocking(move || {
            // Cancellation of the HTTP future cannot free a slot while its
            // detached file operation still owns buffers or a mutation lock.
            let _slots = (file_slot, upload_slot);
            runtime.block_on(next.run(request))
        })
        .await
        .unwrap_or_else(|_| error(StatusCode::INTERNAL_SERVER_ERROR));
    }
    next.run(request).await
}

pub(super) async fn observe(
    State((state, counters)): State<(AppState, Arc<Metrics>)>,
    request: Request,
    next: Next,
) -> Response {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str())
        .unwrap_or("unmatched")
        .to_owned();
    let method = request.method().clone();
    let start = Instant::now();
    counters.pending.fetch_add(1, Relaxed);
    let _in_flight = InFlight(&counters.pending);
    let mut response = dispatch(&state, &counters, &route, request, next).await;
    let elapsed = start.elapsed().as_millis() as u64;
    let status = response.status();
    counters.completed.fetch_add(1, Relaxed);
    counters.latency_ms.fetch_add(elapsed, Relaxed);
    if status.is_client_error() {
        counters.client_errors.fetch_add(1, Relaxed);
    }
    if status.is_server_error() {
        counters.server_errors.fetch_add(1, Relaxed);
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        counters.limited.fetch_add(1, Relaxed);
    }
    if route.starts_with("/v1/") || route == "unmatched" {
        if (status.is_client_error() || status.is_server_error())
            && !response
                .headers()
                .get(header::CONTENT_TYPE)
                .is_some_and(|v| v.as_bytes().starts_with(b"application/json"))
        {
            let mut replacement = error(status);
            for key in [header::ALLOW, header::RETRY_AFTER] {
                if let Some(value) = response.headers().get(&key) {
                    replacement.headers_mut().insert(key, value.clone());
                }
            }
            response = replacement;
        }
        // An operator can withdraw a release. An intermediate cache must
        // never advertise a stale "latest" pointer after that transition.
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        eprintln!(
            "{}",
            serde_json::json!({
                "event":"http_request","method":method.as_str(),"route":route,"status":status.as_u16(),"elapsed_ms":elapsed
            })
        );
    }
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    response
}
