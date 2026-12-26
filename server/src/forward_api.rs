//! Port-forward HTTP authorization, selection, presentation and reconciliation waits.
use super::*;

#[derive(Clone, Serialize)]
pub(super) struct PortForwardEntryView {
    pub(super) entry_id: String,
    pub(super) node_id: String,
    pub(super) name: String,
    pub(super) public_address: String,
    pub(super) hostname: Option<String>,
    pub(super) family: String,
    pub(super) protocols: Vec<pmman_protocol::PortForwardProtocol>,
    pub(super) port_ranges: Vec<pmman_protocol::PortForwardRange>,
    pub(super) reserved_ports: Vec<u16>,
    pub(super) enabled: bool,
    pub(super) node_healthy: bool,
    pub(super) total_ports: u32,
    pub(super) allocated_ports: u32,
    pub(super) available_ports: u32,
}

#[derive(Deserialize)]
pub(super) struct PortForwardEntryRequest {
    pub(super) entry_id: String,
    pub(super) node_id: String,
    pub(super) name: String,
    pub(super) public_address: String,
    pub(super) hostname: Option<String>,
    pub(super) family: String,
    pub(super) protocols: Vec<pmman_protocol::PortForwardProtocol>,
    pub(super) port_ranges: Vec<port_forward::PortRange>,
    pub(super) reserved_ports: Vec<u16>,
    pub(super) enabled: bool,
}

#[derive(Deserialize)]
pub(super) struct ClientPortForwardRequest {
    pub(super) device_id: Uuid,
    pub(super) entry_id: Option<String>,
    pub(super) protocols: Vec<pmman_protocol::PortForwardProtocol>,
    pub(super) target_port: u16,
}

#[derive(Deserialize)]
pub(super) struct UserPortForwardPolicyRequest {
    pub(super) enabled: bool,
    pub(super) max_active_forwards: u32,
    pub(super) allowed_entry_ids: Vec<String>,
    pub(super) allowed_protocols: Vec<pmman_protocol::PortForwardProtocol>,
    pub(super) allowed_target_ports: Option<Vec<u16>>,
    pub(super) allowed_families: Vec<String>,
}

fn entry_contains_port(entry: &port_forward::EntryRecord, port: u16) -> bool {
    entry
        .ranges
        .iter()
        .any(|range| range.start <= port && port <= range.end)
}

fn validate_entry_service_ports(
    entry: &port_forward::EntryRecord,
    node: &Node,
) -> Result<(), String> {
    // These services are part of the node's control/data plane.  An admin may
    // explicitly reserve one in an entry, but it must never be allocated to a
    // client by accident.
    let mut protected = [22u16, 53, 80, 443].into_iter().collect::<HashSet<_>>();
    if let Some(port) = endpoint_port(&node.wireguard_endpoint) {
        protected.insert(port);
    }
    if let Some(port) = endpoint_port(&node.probe_endpoint) {
        protected.insert(port);
    }
    for port in protected {
        if entry_contains_port(entry, port) && !entry.reserved_ports.contains(&port) {
            return Err(format!(
                "端口范围包含节点系统端口 {port}，请将其加入保留端口后再保存"
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Serialize)]
pub(super) struct PortForwardView {
    pub(super) forward_id: String,
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) device_id: Uuid,
    pub(super) entry_id: String,
    pub(super) node_id: String,
    pub(super) protocols: Vec<pmman_protocol::PortForwardProtocol>,
    pub(super) public_address: String,
    pub(super) public_host: Option<String>,
    pub(super) public_port: u16,
    pub(super) target_address: String,
    pub(super) target_port: u16,
    pub(super) state: String,
    pub(super) config_version: u64,
    pub(super) created_at: DateTime<Utc>,
    pub(super) updated_at: DateTime<Utc>,
    pub(super) expires_at: Option<DateTime<Utc>>,
    pub(super) error_message: Option<String>,
}

fn entry_view(
    state: &AppState,
    entry: &port_forward::EntryRecord,
    counts: &HashMap<String, u32>,
) -> PortForwardEntryView {
    let total_ports = entry
        .ranges
        .iter()
        .map(|range| u32::from(range.end) - u32::from(range.start) + 1)
        .sum::<u32>();
    let allocated_ports = counts.get(&entry.entry_id).copied().unwrap_or_default();
    // A reserved port outside the configured ranges is not a resource in
    // this entry and must not reduce its advertised capacity.
    let reserved = entry
        .reserved_ports
        .iter()
        .filter(|port| {
            entry
                .ranges
                .iter()
                .any(|range| range.start <= **port && **port <= range.end)
        })
        .collect::<HashSet<_>>()
        .len() as u32;
    let available_ports = total_ports
        .saturating_sub(reserved)
        .saturating_sub(allocated_ports);
    let node_healthy = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .get(&entry.node_id)
        .is_some_and(node_is_healthy);
    PortForwardEntryView {
        entry_id: entry.entry_id.clone(),
        node_id: entry.node_id.clone(),
        name: entry.name.clone(),
        public_address: entry.public_address.clone(),
        hostname: entry.hostname.clone(),
        family: entry.family.clone(),
        protocols: entry.protocols.clone(),
        port_ranges: entry
            .ranges
            .iter()
            .map(|range| pmman_protocol::PortForwardRange {
                start: range.start,
                end: range.end,
            })
            .collect(),
        reserved_ports: entry.reserved_ports.clone(),
        enabled: entry.enabled,
        node_healthy,
        total_ports,
        allocated_ports,
        available_ports,
    }
}

fn forward_view(
    (allocation, public_address, public_host): (
        port_forward::AllocationRecord,
        String,
        Option<String>,
    ),
) -> PortForwardView {
    PortForwardView {
        forward_id: allocation.forward_id,
        user_id: allocation.user_id,
        username: allocation.username,
        device_id: allocation.device_id,
        entry_id: allocation.entry_id,
        node_id: allocation.node_id,
        protocols: allocation.protocols,
        public_address,
        public_host,
        public_port: allocation.public_port,
        target_address: allocation.target_address,
        target_port: allocation.target_port,
        state: allocation.state,
        config_version: allocation.config_version,
        created_at: allocation.created_at,
        updated_at: allocation.updated_at,
        expires_at: allocation.expires_at,
        error_message: allocation.error_message,
    }
}

pub(super) fn protocols_supported(
    requested: &[pmman_protocol::PortForwardProtocol],
    supported: &[pmman_protocol::PortForwardProtocol],
) -> bool {
    !requested.is_empty()
        && requested
            .iter()
            .all(|protocol| supported.contains(protocol))
}

fn target_port_allowed(policy: &port_forward::PolicyRecord, port: u16) -> bool {
    policy
        .allowed_target_ports
        .as_ref()
        .is_none_or(|ports| ports.contains(&port))
}

pub(super) async fn list_client_forward_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<PortForwardEntryView>>, StatusCode> {
    let principal = authenticate(&state, &headers)?;
    let policy = state
        .port_forward_store
        .policy(&principal.user_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !policy.enabled || policy.max_active_forwards == 0 {
        return Ok(Json(Vec::new()));
    }
    let entries = state
        .port_forward_store
        .entries()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let counts = state
        .port_forward_store
        .counts()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(
        entries
            .into_iter()
            .filter_map(|mut entry| {
                if !entry.enabled
                    || !policy.allowed_entry_ids.contains(&entry.entry_id)
                    || !policy.allowed_families.contains(&entry.family)
                {
                    return None;
                }
                entry
                    .protocols
                    .retain(|p| policy.allowed_protocols.contains(p));
                if entry.protocols.is_empty() {
                    return None;
                }
                let view = entry_view(&state, &entry, &counts);
                view.node_healthy.then_some(view)
            })
            .collect(),
    ))
}

pub(super) async fn get_client_forward_quota(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<pmman_protocol::PortForwardQuota>, StatusCode> {
    let principal = authenticate(&state, &headers)?;
    let policy = state
        .port_forward_store
        .policy(&principal.user_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let used = state
        .port_forward_store
        .active_count(&principal.user_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(pmman_protocol::PortForwardQuota {
        enabled: policy.enabled,
        limit: policy.max_active_forwards,
        used,
        available: policy.max_active_forwards.saturating_sub(used),
        allowed_target_ports: policy.allowed_target_ports,
    }))
}

pub(super) async fn list_client_forwards(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<PortForwardView>>, StatusCode> {
    let principal = authenticate(&state, &headers)?;
    let rows = state
        .port_forward_store
        .history(Some(&principal.user_id))
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(rows.into_iter().map(forward_view).collect()))
}

pub(super) async fn create_client_forward(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<ClientPortForwardRequest>,
) -> Result<Json<PortForwardView>, (StatusCode, Json<ErrorResponse>)> {
    let principal = authenticate(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "客户端会话无效".into(),
            }),
        )
    })?;
    expire_client_leases(&state, Utc::now()).map_err(server_error)?;
    let (allocation, endpoint) = {
        let devices = state.devices.read().expect("device registry poisoned");
        let users = state.users.read().expect("user registry poisoned");
        if !users
            .get(&principal.username)
            .is_some_and(|user| user.enabled && user.user_id == principal.user_id)
        {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(ErrorResponse {
                    error: "客户端会话无效".into(),
                }),
            ));
        }
        let policy = state
            .port_forward_store
            .policy(&principal.user_id)
            .map_err(server_error)?;
        if !policy.enabled || policy.max_active_forwards == 0 {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ErrorResponse {
                    error: "当前账户未授权端口转发".into(),
                }),
            ));
        }
        if input.target_port == 0 {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "目标端口必须在 1 到 65535 之间".into(),
                }),
            ));
        }
        if state
            .port_forward_store
            .active_count(&principal.user_id)
            .map_err(server_error)?
            >= policy.max_active_forwards
        {
            return Err((
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: "已达到端口转发最大并发数".into(),
                }),
            ));
        }
        if !protocols_supported(&input.protocols, &policy.allowed_protocols)
            || !target_port_allowed(&policy, input.target_port)
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ErrorResponse {
                    error: "请求的协议或目标端口未获授权".into(),
                }),
            ));
        }
        let device = devices
            .get(&input.device_id)
            .filter(|device| device.user_id == principal.user_id && device.status == "active")
            .cloned()
            .ok_or((
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: "目标设备未连接".into(),
                }),
            ))?;
        let entries = state.port_forward_store.entries().map_err(server_error)?;
        let counts = state.port_forward_store.counts().map_err(server_error)?;
        let entry = if let Some(id) = input.entry_id.as_ref() {
            entries
                .iter()
                .find(|e| &e.entry_id == id)
                .cloned()
                .ok_or_else(|| release_error(StatusCode::NOT_FOUND, "指定的端口转发入口不存在"))?
        } else {
            entries
                .iter()
                .find(|entry| {
                    entry.enabled
                        && policy.allowed_entry_ids.contains(&entry.entry_id)
                        && policy.allowed_families.contains(&entry.family)
                        && protocols_supported(&input.protocols, &entry.protocols)
                        && {
                            let view = entry_view(&state, entry, &counts);
                            view.node_healthy && view.available_ports > 0
                        }
                })
                .cloned()
                .ok_or_else(|| release_error(StatusCode::CONFLICT, "没有可用的端口转发入口"))?
        };
        let node_healthy = state
            .nodes
            .read()
            .expect("node registry poisoned")
            .get(&entry.node_id)
            .is_some_and(node_is_healthy);
        if !entry.enabled
            || !node_healthy
            || !policy.allowed_entry_ids.contains(&entry.entry_id)
            || !policy.allowed_families.contains(&entry.family)
            || !protocols_supported(&input.protocols, &entry.protocols)
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ErrorResponse {
                    error: "入口不存在、未授权或不支持请求协议".into(),
                }),
            ));
        }
        let target_address = match entry.family.as_str() {
            "ipv4" => device.ipv4.clone(),
            "ipv6" => device.ipv6.clone(),
            _ => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: "入口地址族无效".into(),
                    }),
                ))
            }
        };
        let allocation = state
            .port_forward_store
            .allocate(
                &principal.user_id,
                &principal.username,
                device.device_id,
                &entry,
                &input.protocols,
                SocketAddr::new(
                    target_address
                        .parse()
                        .map_err(|_| server_error("设备地址无效".into()))?,
                    input.target_port,
                ),
            )
            .map_err(|error| (StatusCode::CONFLICT, Json(ErrorResponse { error })))?;
        (allocation, (entry.public_address, entry.hostname))
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let current = state
            .port_forward_store
            .allocation(&allocation.forward_id)
            .map_err(server_error)?;
        match current {
            Some(current) if current.state == "active" => {
                return Ok(Json(forward_view((current, endpoint.0, endpoint.1))))
            }
            Some(current)
                if matches!(
                    current.state.as_str(),
                    "error" | "releasing" | "released" | "expired"
                ) =>
            {
                return Err((
                    StatusCode::BAD_GATEWAY,
                    Json(ErrorResponse {
                        error: current
                            .error_message
                            .unwrap_or_else(|| "节点未能应用端口转发".into()),
                    }),
                ))
            }
            _ if tokio::time::Instant::now() >= deadline => {
                state
                    .port_forward_store
                    .set_state(
                        &allocation.forward_id,
                        "released",
                        Some("等待节点应用超时"),
                        None,
                    )
                    .map_err(server_error)?;
                return Err((
                    StatusCode::BAD_GATEWAY,
                    Json(ErrorResponse {
                        error: "等待节点应用端口转发超时".into(),
                    }),
                ));
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    }
}

pub(super) async fn delete_client_forward(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> StatusCode {
    let Ok(principal) = authenticate(&state, &headers) else {
        return StatusCode::UNAUTHORIZED;
    };
    let Ok(Some(allocation)) = state.port_forward_store.allocation(&id) else {
        return StatusCode::NOT_FOUND;
    };
    if allocation.user_id != principal.user_id {
        return StatusCode::FORBIDDEN;
    }
    match state
        .port_forward_store
        .set_state(&id, "released", None, None)
    {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub(super) async fn list_admin_forward_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<PortForwardEntryView>>, StatusCode> {
    require_admin(&state, &headers)?;
    let counts = state
        .port_forward_store
        .counts()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(
        state
            .port_forward_store
            .entries()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .iter()
            .map(|entry| entry_view(&state, entry, &counts))
            .collect(),
    ))
}

pub(super) async fn save_admin_forward_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Option<Path<String>>,
    Json(input): Json<PortForwardEntryRequest>,
) -> Result<Json<PortForwardEntryView>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    use port_forward::EntryPrecondition;
    let condition = match (
        headers.get(header::IF_NONE_MATCH),
        headers.get(header::IF_MATCH),
    ) {
        (None, None) => EntryPrecondition::Any,
        (Some(v), None) if v == "*" => EntryPrecondition::Absent,
        (None, Some(v)) if v == "*" => EntryPrecondition::Present,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "入口请求条件无效，请刷新后重试".into(),
                }),
            ))
        }
    };
    if let Some(Path(id)) = path {
        if id != input.entry_id {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "入口 ID 不能修改".into(),
                }),
            ));
        }
    }
    let node = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .get(&input.node_id)
        .cloned();
    let Some(node) = node else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "节点不存在".into(),
            }),
        ));
    };
    let address = input.public_address.parse::<IpAddr>().map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "公网地址无效".into(),
            }),
        )
    })?;
    if (input.family == "ipv4" && !address.is_ipv4())
        || (input.family == "ipv6" && !address.is_ipv6())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "公网地址与地址族不匹配".into(),
            }),
        ));
    }
    let entry = port_forward::EntryRecord {
        entry_id: input.entry_id,
        node_id: input.node_id,
        name: input.name,
        public_address: input.public_address,
        hostname: input.hostname,
        family: input.family,
        protocols: input.protocols,
        ranges: input.port_ranges,
        reserved_ports: input.reserved_ports,
        enabled: input.enabled,
    };
    validate_entry_service_ports(&entry, &node)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    let saved = state
        .port_forward_store
        .save_entry_if(&entry, condition)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    if !saved {
        let error = match condition {
            EntryPrecondition::Absent => "入口 ID 已存在或已被归档，请使用新的 ID",
            _ => "入口已删除或被归档，请刷新列表后重试",
        };
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(ErrorResponse {
                error: error.into(),
            }),
        ));
    }
    let counts = state.port_forward_store.counts().map_err(server_error)?;
    Ok(Json(entry_view(&state, &entry, &counts)))
}

pub(super) async fn delete_admin_forward_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> StatusCode {
    if let Err(status) = require_admin(&state, &headers) {
        return status;
    }
    match state.port_forward_store.delete_entry(&id) {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::CONFLICT,
    }
}

pub(super) async fn list_admin_forward_allocations(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<PortForwardView>>, StatusCode> {
    require_admin(&state, &headers)?;
    let rows = state
        .port_forward_store
        .history(None)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(rows.into_iter().map(forward_view).collect()))
}

pub(super) async fn revoke_admin_forward(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> StatusCode {
    if let Err(status) = require_admin(&state, &headers) {
        return status;
    }
    match state
        .port_forward_store
        .set_state(&id, "released", None, None)
    {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::NOT_FOUND,
    }
}

pub(super) async fn get_user_forward_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(username): Path<String>,
) -> Result<Json<port_forward::PolicyRecord>, StatusCode> {
    require_admin(&state, &headers)?;
    let users = state.users.read().expect("user registry poisoned");
    let user = users.get(&username).ok_or(StatusCode::NOT_FOUND)?;
    expected_user(&headers, &user.user_id)?;
    Ok(Json(
        state
            .port_forward_store
            .policy(&user.user_id)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

pub(super) async fn set_user_forward_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(username): Path<String>,
    Json(input): Json<UserPortForwardPolicyRequest>,
) -> Result<Json<port_forward::PolicyRecord>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    let users = state.users.read().expect("user registry poisoned");
    let user = users.get(&username).ok_or((
        StatusCode::NOT_FOUND,
        Json(ErrorResponse {
            error: "用户不存在".into(),
        }),
    ))?;
    expected_user(&headers, &user.user_id).map_err(expected_user_error)?;
    let policy = port_forward::PolicyRecord {
        enabled: input.enabled,
        max_active_forwards: input.max_active_forwards,
        allowed_entry_ids: input.allowed_entry_ids,
        allowed_protocols: input.allowed_protocols,
        allowed_target_ports: input.allowed_target_ports,
        allowed_families: input.allowed_families,
    };
    let entries = state.port_forward_store.entries().map_err(server_error)?;
    if policy
        .allowed_entry_ids
        .iter()
        .any(|entry_id| !entries.iter().any(|entry| entry.entry_id == *entry_id))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "授权入口包含不存在的入口".into(),
            }),
        ));
    }
    state
        .port_forward_store
        .save_policy(&user.user_id, &policy)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    Ok(Json(policy))
}
