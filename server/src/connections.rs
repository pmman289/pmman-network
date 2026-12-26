//! Device generations, connection handshakes, renewal and revocation.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Device {
    pub(super) device_id: Uuid,
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) public_key: String,
    pub(super) node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) legacy_peer: Option<LegacyPeer>,
    #[serde(default)]
    pub(super) entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) split_route_source: Option<String>,
    pub(super) ipv4: String,
    pub(super) ipv6: String,
    pub(super) ipv4_mode: String,
    pub(super) ipv6_mode: String,
    pub(super) status: String,
    pub(super) config_version: u64,
    pub(super) last_seen_at: DateTime<Utc>,
    #[serde(default)]
    pub(super) traffic: pmman_protocol::TrafficStats,
    #[serde(skip)]
    pub(super) session_traffic: pmman_protocol::TrafficStats,
}

impl Device {
    pub(super) fn local_gateway(&self) -> bool {
        self.node_id == "legacy" && self.entry_id.is_none()
    }
    pub(super) fn belongs_to_node(&self, node_id: &str) -> bool {
        self.node_id == node_id && !self.local_gateway()
    }
    pub(super) fn gateway_cleanup_pending(&self, gateway: &GatewayConfig) -> bool {
        self.local_gateway()
            && self.status == "revoked"
            && match &self.legacy_peer {
                Some(LegacyPeer::Installed(_)) => true,
                Some(LegacyPeer::Removed) => false,
                None => gateway.interface.is_some(),
            }
    }
}

#[derive(Deserialize)]
pub(super) struct RegisterRequest {
    pub(super) public_key: String,
    #[serde(default = "internal_mode")]
    pub(super) ipv4_mode: String,
    #[serde(default = "internal_mode")]
    pub(super) ipv6_mode: String,
    #[serde(default)]
    pub(super) split_route_source: Option<String>,
}

fn internal_mode() -> String {
    "internal".into()
}

#[derive(Deserialize)]
pub(super) struct ClientConnectionRequest {
    #[serde(default)]
    pub(super) node_id: Option<String>,
    #[serde(default)]
    pub(super) entry_id: Option<String>,
    #[serde(flatten)]
    pub(super) registration: RegisterRequest,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct DeviceConfig {
    #[serde(default)]
    pub(super) rate_limit: NodeRateLimit,
    pub(super) device_id: Uuid,
    pub(super) ipv4: String,
    pub(super) ipv6: String,
    pub(super) routes: Vec<String>,
    pub(super) ipv4_mode: String,
    pub(super) ipv6_mode: String,
    pub(super) dns_servers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) dns_policy: Option<pmman_protocol::ClientDnsPolicy>,
    pub(super) server_public_key: String,
    pub(super) endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) physical_node_id: Option<String>,
    pub(super) config_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) previous_public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) gateway_ipv4: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) gateway_ipv6: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) split_route_source: Option<String>,
}

#[cfg(test)]
pub(super) fn config(device: &Device, gateway: &GatewayConfig) -> DeviceConfig {
    config_with_routes(
        device,
        gateway,
        DEFAULT_INTERNAL_CIDRS
            .iter()
            .map(|route| (*route).to_string())
            .collect(),
        None,
    )
}

fn config_with_routes(
    device: &Device,
    gateway: &GatewayConfig,
    routes: Vec<String>,
    previous_public_key: Option<String>,
) -> DeviceConfig {
    // Routes are injected from AppState by the caller. Keep this helper's
    // historical shape for tests and the legacy single-gateway endpoint.
    DeviceConfig {
        rate_limit: NodeRateLimit::default(),
        device_id: device.device_id,
        ipv4: format!("{}/32", device.ipv4),
        ipv6: format!("{}/128", device.ipv6),
        routes,
        ipv4_mode: device.ipv4_mode.clone(),
        ipv6_mode: device.ipv6_mode.clone(),
        dns_servers: Vec::new(),
        dns_policy: None,
        server_public_key: gateway.server_public_key.clone(),
        endpoint: gateway.endpoint.clone(),
        entry_id: device.entry_id.clone(),
        physical_node_id: (!device.local_gateway()).then(|| device.node_id.clone()),
        config_version: device.config_version,
        previous_public_key,
        gateway_ipv4: None,
        gateway_ipv6: None,
        split_route_source: device.split_route_source.clone(),
    }
}

pub(super) fn persist_devices(
    state: &AppState,
    devices: &HashMap<Uuid, Device>,
) -> Result<(), String> {
    let Some(database) = &state.database else {
        return Ok(());
    };
    let payload = serde_json::to_string(devices).map_err(|_| "设备记录编码失败".to_string())?;
    database.put_document("devices", &payload)
}

pub(super) fn load_device_registry(state: &AppState) -> Result<(), String> {
    let Some(database) = &state.database else {
        return Ok(());
    };
    let payload = database.get_document("devices")?;
    let mut devices: HashMap<Uuid, Device> = payload
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| "设备记录格式错误")?
        .unwrap_or_default();
    for (id, device) in &mut devices {
        if *id != device.device_id {
            return Err("设备 ID 与记录索引不一致".into());
        }
        // Very old physical-node records may predate the access directory.
        if device.local_gateway()
            && device.legacy_peer.is_none()
            && state.gateway.interface.is_none()
        {
            if let Some(default) = state
                .node_access_entries
                .read()
                .expect("access entry registry poisoned")
                .values()
                .find(|e| e.node_id == "legacy" && e.is_default)
            {
                device.entry_id = Some(default.entry_id.clone());
            }
        }
        // Older local records carry a key but predate interface tracking.
        // Bind once, before the recovery transaction, never to a replacement
        // interface on subsequent restarts.
        if device.local_gateway() && device.status != "released" && device.legacy_peer.is_none() {
            device.legacy_peer = state.gateway.interface.clone().map(LegacyPeer::Installed);
        }
    }
    revoke_restored_devices(&mut devices);
    // A pre-PostgreSQL database can contain mappings without a device file.
    // Reconcile even an empty device set before authorizing the first node.
    lifecycle::recover(database, state, &devices, payload.is_some())?;
    if lifecycle::reconcile_gateway(state, &mut devices, None).is_err() {
        eprintln!("{}", serde_json::json!({"event":"gateway_cleanup_pending"}));
    }
    *state.devices.write().expect("device registry poisoned") = devices;
    Ok(())
}

pub(super) fn revoke_restored_devices(devices: &mut HashMap<Uuid, Device>) {
    // A persisted device is an address/key history record, not proof that a
    // client survived a master restart. The next client connection creates a
    // fresh active authorization for the same identity/address.
    for device in devices.values_mut() {
        // Account-deletion tombstones whose node cleanup was acknowledged
        // retain their released addresses across master restarts.
        if device.status == "released" {
            continue;
        }
        device.status = "revoked".into();
        // Revoking live authorization does not erase historical activity.
        // Keep unknown legacy timestamps unchanged rather than inventing one.
    }
}

pub(super) async fn list_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Device>>, StatusCode> {
    require_admin(&state, &headers)?;
    expire_client_leases(&state, Utc::now()).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut devices: Vec<_> = state
        .devices
        .read()
        .expect("device registry poisoned")
        .values()
        .cloned()
        .collect();
    devices.sort_by_key(|device| (device.status != "active", device.ipv4.clone()));
    Ok(Json(devices))
}

pub(super) fn register_device(
    state: &AppState,
    principal: Principal,
    input: RegisterRequest,
    node_id: &str,
    gateway: &GatewayConfig,
    apply_gateway_peer: bool,
) -> Result<Json<DeviceConfig>, (StatusCode, Json<ErrorResponse>)> {
    register_selected_device(
        state,
        principal,
        input,
        node_id,
        gateway,
        apply_gateway_peer,
        None,
    )
}

pub(super) fn register_selected_device(
    state: &AppState,
    principal: Principal,
    input: RegisterRequest,
    node_id: &str,
    gateway: &GatewayConfig,
    apply_gateway_peer: bool,
    entry: Option<(&NodeAccessEntry, &NodeNetworkConfig)>,
) -> Result<Json<DeviceConfig>, (StatusCode, Json<ErrorResponse>)> {
    let mode_allowed = |mode: &str, allow_global: bool, allow_split: bool| match mode {
        "internal" => true,
        "global" => allow_global,
        "split" => allow_split,
        _ => false,
    };
    if !mode_allowed(
        &input.ipv4_mode,
        principal.allow_ipv4_global,
        principal.allow_ipv4_split,
    ) || !mode_allowed(
        &input.ipv6_mode,
        principal.allow_ipv6_global,
        principal.allow_ipv6_split,
    ) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "所选流量模式未获主控授权".into(),
            }),
        ));
    }
    if input.public_key.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "客户端公钥不能为空".into(),
            }),
        ));
    }
    let mut devices = state.devices.write().expect("device registry poisoned");
    if let Some((selected, network)) = entry {
        // Selection and policy validation precede this lock. A fast migration
        // may have been confirmed in that window, before we owned a lease.
        let (owner, current) = resolve_client_entry(state, Some(&selected.entry_id), None, true)
            .map_err(|error| release_error(StatusCode::CONFLICT, error))?;
        if owner.node_id != node_id
            || owner.gateway.server_public_key != gateway.server_public_key
            || current.wireguard_endpoint != selected.wireguard_endpoint
            || !address_pools::gateway_addresses(network)
                .eq(address_pools::gateway_addresses(&owner.network))
        {
            return Err(release_error(
                StatusCode::CONFLICT,
                "接入配置已变化，请刷新后重试",
            ));
        }
    }
    if devices.values().any(|d| {
        d.user_id != principal.user_id && d.status == "active" && d.public_key == input.public_key
    }) {
        return Err(release_error(
            StatusCode::CONFLICT,
            "客户端公钥已被使用，请重新连接",
        ));
    }
    let mut users = state.users.write().expect("user registry poisoned");
    let pool = state.pool.read().expect("address pool poisoned");
    let account = users
        .get(&principal.username)
        .filter(|user| user.user_id == principal.user_id && user.enabled)
        .cloned()
        .ok_or_else(|| server_error("账户不存在或已停用".into()))?;
    let mut address_registry = state.address_pools.write().expect("address pools poisoned");
    let mut allocation_registry = address_registry.clone();
    if let Some(registry) = allocation_registry.as_mut() {
        registry.refresh(&users, &devices);
    }
    if !mode_allowed(
        &input.ipv4_mode,
        account.allow_ipv4_global,
        account.allow_ipv4_split,
    ) || !mode_allowed(
        &input.ipv6_mode,
        account.allow_ipv6_global,
        account.allow_ipv6_split,
    ) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "所选流量模式未获主控授权".into(),
            }),
        ));
    }
    let fixed_pair = user_fixed_pair(&account).map_err(server_error)?;
    let (used4, used6) = address_occupancy(&users, &devices, Some(&principal.user_id));
    let mut existing = devices
        .values()
        .find(|d| d.user_id == principal.user_id)
        .cloned();
    let old_pair = existing
        .as_ref()
        .map(|device| (device.ipv4.clone(), device.ipv6.clone()))
        .or_else(|| user_lease(&account));
    let pair = if let Some(registry) = allocation_registry.as_ref() {
        registry
            .allocate(state, &account, &users, &devices, old_pair.as_ref())
            .map_err(|error| (StatusCode::CONFLICT, Json(ErrorResponse { error })))?
    } else if let Some(pair) = fixed_pair {
        if address_conflict(&pair, &used4, &used6) {
            return Err((
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: "固定地址已被其他用户或设备占用".into(),
                }),
            ));
        }
        pair
    } else if let Some(pair) = old_pair
        .filter(|pair| pool.contains(&pair.0, &pair.1) && !address_conflict(pair, &used4, &used6))
    {
        pair
    } else {
        pool.allocate_dual(&used4, &used6).ok_or_else(|| {
            server_error(format!("地址池已耗尽（{}，可用地址：0）", pool.ipv4_cidr()))
        })?
    };
    if let Some(old) = existing
        .as_mut()
        .filter(|d| d.gateway_cleanup_pending(&state.gateway))
    {
        // Overwriting the only copy of an unremoved key would make future
        // retries impossible. Reinstalling that same key/address on its own
        // interface instead supersedes the old generation under this lock.
        let replacing_same_peer = apply_gateway_peer
            && old.public_key == input.public_key
            && old.ipv4 == pair.0
            && old.ipv6 == pair.1
            && match &old.legacy_peer {
                Some(LegacyPeer::Installed(interface)) => {
                    state.gateway.interface.as_ref() == Some(interface)
                }
                _ => state.gateway.interface.is_some(),
            };
        if !replacing_same_peer {
            lifecycle::reconcile_gateway(state, &mut devices, Some(&[old.device_id]))
                .map_err(|error| release_error(StatusCode::CONFLICT, error))?;
            *old = devices[&old.device_id].clone();
        }
    }
    if let Some(existing) = &existing {
        if address_registry.is_some() && (existing.ipv4 != pair.0 || existing.ipv6 != pair.1) {
            let forwards: Vec<_> = state
                .port_forward_store
                .allocations(Some(&existing.user_id))
                .map_err(server_error)?
                .into_iter()
                .filter(|a| {
                    a.device_id == existing.device_id
                        && ((existing.ipv4 != pair.0 && a.target_address == existing.ipv4)
                            || (existing.ipv6 != pair.1 && a.target_address == existing.ipv6))
                })
                .collect();
            if existing.status != "active" {
                for a in forwards
                    .iter()
                    .filter(|a| !matches!(a.state.as_str(), "released" | "expired" | "releasing"))
                {
                    state
                        .port_forward_store
                        .set_state(&a.forward_id, "releasing", Some("客户端地址即将变更"), None)
                        .map_err(server_error)?;
                }
            }
            let forwarding_clean = existing.status != "active"
                && address_pools::prepare_forward_cleanup(
                    state,
                    &mut address_registry,
                    &users,
                    &devices,
                    existing,
                    existing.ipv4 != pair.0,
                    existing.ipv6 != pair.1,
                )
                .map_err(server_error)?;
            if existing.status == "active"
                || !user_deletion::prior_device_cleanup_confirmed(state, existing)
                || !forwarding_clean
                || forwards
                    .iter()
                    .any(|a| !matches!(a.state.as_str(), "released" | "expired"))
            {
                return Err((
                    StatusCode::CONFLICT,
                    Json(ErrorResponse {
                        error: "地址策略已变更，旧连接及端口映射尚未清理，请断开后稍候重试".into(),
                    }),
                ));
            }
        }
        let gateway_changed = existing.local_gateway() != (node_id == "legacy" && entry.is_none());
        if existing.status == "active"
            && (existing.ipv4 != pair.0
                || existing.ipv6 != pair.1
                || existing.node_id != node_id
                || gateway_changed)
        {
            return Err((
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: "该账户已有活动连接，请先断开再变更地址或节点".into(),
                }),
            ));
        }
        if existing.status == "revoked"
            && (existing.node_id != node_id || gateway_changed)
            && !user_deletion::prior_device_cleanup_confirmed(state, existing)
        {
            return Err((
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: "旧节点尚未确认连接清理，请稍后重试".into(),
                }),
            ));
        }
    }
    let previous_public_key = existing
        .as_ref()
        .filter(|device| device.public_key != input.public_key)
        .map(|device| device.public_key.clone());
    let device = Device {
        device_id: existing
            .as_ref()
            .map(|device| device.device_id)
            .unwrap_or_else(Uuid::new_v4),
        user_id: principal.user_id.clone(),
        username: principal.username.clone(),
        public_key: input.public_key,
        node_id: node_id.into(),
        legacy_peer: state
            .gateway
            .interface
            .clone()
            .filter(|_| apply_gateway_peer)
            .map(LegacyPeer::Installed),
        entry_id: entry.map(|(e, _)| e.entry_id.clone()),
        split_route_source: input.split_route_source,
        ipv4: pair.0.clone(),
        ipv6: pair.1.clone(),
        ipv4_mode: input.ipv4_mode,
        ipv6_mode: input.ipv6_mode,
        status: "active".into(),
        config_version: existing
            .as_ref()
            .map_or(Some(1), |d| d.config_version.checked_add(1))
            .ok_or_else(|| server_error("设备版本溢出".into()))?,
        last_seen_at: Utc::now(),
        traffic: existing
            .as_ref()
            .map(|device| device.traffic)
            .unwrap_or_default(),
        session_traffic: pmman_protocol::TrafficStats::default(),
    };
    let routes = address_pools::internal_routes_with_registry(state, address_registry.as_ref());
    let response = config_with_routes(&device, gateway, routes, previous_public_key);
    let restore_forwards = existing.as_ref().is_some_and(|old| {
        old.device_id == device.device_id
            && ((old.ipv4 == device.ipv4 && old.ipv6 == device.ipv6)
                || (address_registry.is_some()
                    && (old.ipv4 == device.ipv4 || old.ipv6 == device.ipv6)))
    });
    let device_id = device.device_id;
    let mut next_devices = devices.clone();
    next_devices.insert(device_id, device.clone());
    let mut next_users = users.clone();
    let user = next_users
        .get_mut(&principal.username)
        .expect("user disappeared");
    let lease_changed = user.leased_ipv4.as_deref() != Some(pair.0.as_str())
        || user.leased_ipv6.as_deref() != Some(pair.1.as_str());
    user.leased_ipv4 = Some(pair.0.clone());
    user.leased_ipv6 = Some(pair.1.clone());
    let mut next_registry = address_registry.clone();
    let mut save = || -> Result<(), String> {
        if let Some(next) = next_registry.as_mut() {
            address_pools::save_generation(
                state,
                next.revision,
                next,
                &next_users,
                &next_devices,
                true,
                restore_forwards.then_some(device_id),
            )?;
        } else {
            if lease_changed {
                persist_users(state, &next_users)?;
            }
            persist_devices(state, &next_devices)?;
        }
        Ok(())
    };
    if let Some(interface) = state
        .gateway
        .interface
        .as_deref()
        .filter(|_| apply_gateway_peer)
    {
        publish_peer(
            existing.as_ref(),
            &device,
            |peer| add_gateway_peer(&state.gateway, peer),
            |key| remove_gateway_peer(&state.gateway, interface, key),
            save,
        )
        .map_err(server_error)?;
    } else {
        save().map_err(server_error)?;
    }
    *users = next_users;
    *address_registry = next_registry;
    *devices = next_devices;
    // Rotating a device generation always rotates its P2P authorization,
    // even when a compatibility client reuses the public key.
    state
        .p2p
        .write()
        .expect("p2p registry poisoned")
        .remove(&device_id);
    if restore_forwards && state.database.is_none() {
        state
            .port_forward_store
            .restore_device(device_id, &pair.0, &pair.1)
            .map_err(server_error)?;
    }
    Ok(Json(response))
}

pub(super) async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<RegisterRequest>,
) -> Result<Json<DeviceConfig>, (StatusCode, Json<ErrorResponse>)> {
    let principal = authenticate(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "请先登录并提供有效会话".into(),
            }),
        )
    })?;
    if (state.database.is_some() || state.gateway.interface.is_some()) && !state.gateway.available()
    {
        return Err(release_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "未配置单机网关，请使用客户端节点连接接口",
        ));
    }
    if (state.gateway.interface.is_some() || state.database.is_some())
        && !valid_wireguard_key(&input.public_key)
    {
        return Err(release_error(
            StatusCode::BAD_REQUEST,
            "客户端 WireGuard 公钥无效",
        ));
    }
    register_device(&state, principal, input, "legacy", &state.gateway, true)
}

#[cfg(test)]
pub(super) fn node_device_config(
    node: &Node,
    device: DeviceConfig,
) -> Result<DeviceConfig, String> {
    node_device_config_with_capability(
        node,
        device,
        &DEFAULT_INTERNAL_CIDRS
            .iter()
            .map(|route| (*route).to_string())
            .collect::<Vec<_>>(),
        None,
        None,
    )
}

fn client_geosite(
    state: &AppState,
    node: &ConnectionNode,
) -> Result<Option<pmman_protocol::GeositeConfig>, String> {
    let network = &node.network;
    let required = !network.dns_servers.is_empty() || network.pmmandns_geosite_enabled;
    if !required {
        return Ok(None);
    }
    match current_geosite(state)? {
        Some((manifest, _)) => Ok(Some(geosite_config(&manifest))),
        None => Err("该节点需要客户端 DNS 分流，但主控没有可用的 geosite 资源".into()),
    }
}

#[cfg(test)]
pub(super) fn node_device_config_with_capability(
    node: &Node,
    device: DeviceConfig,
    internal_cidrs: &[String],
    split_route_source: Option<&str>,
    geosite: Option<pmman_protocol::GeositeConfig>,
) -> Result<DeviceConfig, String> {
    connection_config(
        &ConnectionNode::snapshot(node, split_route_source == Some("client_builtin_v1")),
        device,
        internal_cidrs,
        split_route_source,
        geosite,
    )
}

fn connection_config(
    node: &ConnectionNode,
    mut device: DeviceConfig,
    internal_cidrs: &[String],
    split_route_source: Option<&str>,
    geosite: Option<pmman_protocol::GeositeConfig>,
) -> Result<DeviceConfig, String> {
    let network = &node.network;
    network.validate_managed_dns()?;
    device.rate_limit = node.rate_limit;
    device.routes = internal_cidrs.to_vec();
    device.gateway_ipv4 = network.gateway_ipv4.clone();
    device.gateway_ipv6 = network.gateway_ipv6.clone();
    if let Some(source) = split_route_source.filter(|source| *source != "client_builtin_v1") {
        return Err(format!("客户端声明了不支持的分流规则来源：{source}"));
    }
    device.split_route_source = split_route_source
        .filter(|source| *source == "client_builtin_v1")
        .map(str::to_owned);
    for (mode, ipv6) in [(&device.ipv4_mode, false), (&device.ipv6_mode, true)] {
        let routes = match (mode.as_str(), ipv6) {
            ("internal", _) => Vec::new(),
            ("global", false) => vec!["0.0.0.0/1".into(), "128.0.0.0/1".into()],
            ("global", true) => vec!["::/1".into(), "8000::/1".into()],
            ("split", false) if device.split_route_source.is_some() => Vec::new(),
            ("split", true) if device.split_route_source.is_some() => Vec::new(),
            ("split", false) => network
                .ipv4_split_routes
                .clone()
                .ok_or("节点未配置 IPv4 分流表，请升级客户端或配置旧版分流表")?,
            ("split", true) => network
                .ipv6_split_routes
                .clone()
                .ok_or("节点未配置 IPv6 分流表，请升级客户端或配置旧版分流表")?,
            _ => return Err("流量模式无效".into()),
        };
        device.routes.extend(routes);
    }
    // An internal-network connection always prefers the node DNS. The
    // Windows service appends the pre-existing local DNS servers as fallback.
    device.dns_servers.clone_from(&network.dns_servers);
    let mut foreign_rules = network.pmmandns_foreign_rules.clone();
    foreign_rules.extend(
        network
            .pmmandns_rules
            .iter()
            .map(|rule| rule.suffix.clone()),
    );
    if !device.dns_servers.is_empty()
        && (geosite.is_some()
            || !network.pmmandns_domestic_rules.is_empty()
            || !foreign_rules.is_empty())
    {
        device.dns_policy = Some(pmman_protocol::ClientDnsPolicy {
            geosite,
            domestic_rules: network.pmmandns_domestic_rules.clone(),
            foreign_rules,
        });
    }
    device.routes.sort();
    device.routes.dedup();
    Ok(device)
}

fn installed_node(
    state: &AppState,
    node_id: &str,
    device_id: Uuid,
    public_key: &str,
    config_version: u64,
) -> Result<Option<ConnectionNode>, String> {
    let devices = state.devices.read().expect("device registry poisoned");
    let Some(current) = devices.get(&device_id) else {
        return Err("租约已不存在".into());
    };
    if current.status != "active"
        || current.node_id != node_id
        || current.public_key != public_key
        || current.config_version != config_version
    {
        return Err("连接请求已被撤销或替代".into());
    }
    let nodes = state.nodes.read().expect("node registry poisoned");
    let node = nodes.get(node_id).ok_or("节点不存在")?;
    if !node_is_healthy(node) {
        return Err("节点已离线或停用".into());
    }
    if let Some(error) = node.sync_errors.iter().find(|error| {
        error.device_id == device_id
            && error.public_key == public_key
            && error.config_version == config_version
    }) {
        return Err(format!(
            "节点安装 peer/返回路由失败：{}",
            error.error.chars().take(200).collect::<String>()
        ));
    }
    let installed = node.applied_route_table == node.route_table
        && node.applied.iter().any(|peer| {
            peer.device_id == device_id
                && peer.public_key == public_key
                && peer.config_version == config_version
        });
    // Copy the effective configuration only when installation is confirmed.
    // No disk or network access while holding the device and node guards.
    Ok(installed.then(|| {
        ConnectionNode::snapshot(
            node,
            current.split_route_source.as_deref() == Some("client_builtin_v1"),
        )
    }))
}

pub(super) async fn client_connect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<ClientConnectionRequest>,
) -> Result<Json<DeviceConfig>, (StatusCode, Json<ErrorResponse>)> {
    let principal = authenticate(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "客户端会话无效".into(),
            }),
        )
    })?;
    if !valid_wireguard_key(&input.registration.public_key) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "客户端 WireGuard 公钥无效".into(),
            }),
        ));
    }
    let split_route_source = input.registration.split_route_source.clone();
    let (node, access_entry) = resolve_client_entry(
        &state,
        input.entry_id.as_deref(),
        input.node_id.as_deref(),
        split_route_source.as_deref() == Some("client_builtin_v1"),
    )
    .map_err(|error| (StatusCode::CONFLICT, Json(ErrorResponse { error })))?;
    let geosite = client_geosite(&state, &node).map_err(|error| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ErrorResponse { error }),
        )
    })?;
    // Validate requested route policy before allocating a lease.
    let public_key = input.registration.public_key.clone();
    let check = DeviceConfig {
        rate_limit: NodeRateLimit::default(),
        device_id: Uuid::nil(),
        ipv4: String::new(),
        ipv6: String::new(),
        routes: Vec::new(),
        ipv4_mode: input.registration.ipv4_mode.clone(),
        ipv6_mode: input.registration.ipv6_mode.clone(),
        dns_servers: Vec::new(),
        dns_policy: None,
        server_public_key: String::new(),
        endpoint: String::new(),
        entry_id: None,
        physical_node_id: None,
        config_version: 0,
        previous_public_key: None,
        gateway_ipv4: None,
        gateway_ipv6: None,
        split_route_source: None,
    };
    let internal_cidrs = address_pools::internal_routes(&state);
    connection_config(
        &node,
        check,
        &internal_cidrs,
        split_route_source.as_deref(),
        geosite,
    )
    .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    let mut assigned = register_selected_device(
        &state,
        principal,
        input.registration,
        &node.node_id,
        &node.gateway,
        false,
        Some((&access_entry, &node.network)),
    )?
    .0;
    assigned.endpoint = access_entry.wireguard_endpoint.clone();
    let internal_cidrs = assigned.routes.clone();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
    let failure = loop {
        match installed_node(
            &state,
            &node.node_id,
            assigned.device_id,
            &public_key,
            assigned.config_version,
        ) {
            Ok(Some(current)) => {
                // Harmless DNS/prefix edits are allowed during installation.
                // Never return the snapshot captured before the lease existed.
                assigned
                    .server_public_key
                    .clone_from(&current.gateway.server_public_key);
                let result = client_geosite(&state, &current).and_then(|geosite| {
                    connection_config(
                        &current,
                        assigned.clone(),
                        &internal_cidrs,
                        split_route_source.as_deref(),
                        geosite,
                    )
                });
                match result {
                    Ok(config) => return Ok(Json(config)),
                    Err(error) => break error,
                }
            }
            Err(error) => break error,
            Ok(None) if tokio::time::Instant::now() >= deadline => {
                break "等待节点安装确认超时，已撤销本次连接".into()
            }
            Ok(None) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    };
    if let Err(error) = revoke_failed_connection(&state, &assigned, &public_key) {
        return Err(server_error(format!(
            "{failure}；连接失败状态保存异常：{error}"
        )));
    }
    Err(server_error(failure))
}

pub(super) fn revoke_failed_connection(
    state: &AppState,
    assigned: &DeviceConfig,
    public_key: &str,
) -> Result<(), String> {
    let mut devices = state.devices.write().expect("device registry poisoned");
    if !devices.get(&assigned.device_id).is_some_and(|device| {
        device.status == "active"
            && device.public_key == public_key
            && device.config_version == assigned.config_version
    }) {
        return Ok(());
    }
    let mut next = devices.clone();
    let device = next
        .get_mut(&assigned.device_id)
        .expect("device disappeared");
    device.status = "revoked".into();
    device.last_seen_at = Utc::now();
    lifecycle::Revocation::new(&next, vec![assigned.device_id]).commit(state)?;
    *devices = next;
    Ok(())
}

pub(super) async fn get_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<DeviceConfig>, (StatusCode, Json<ErrorResponse>)> {
    let principal = authenticate(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "请先登录并提供有效会话".into(),
            }),
        )
    })?;
    expire_client_leases(&state, Utc::now()).map_err(server_error)?;
    let devices = state.devices.read().expect("device registry poisoned");
    let device = devices
        .get(&id)
        .filter(|device| device.status == "active" && device.user_id == principal.user_id)
        .cloned()
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "设备不存在、已撤销或无权访问".into(),
            }),
        ))?;
    drop(devices);
    if device.local_gateway() {
        let routes = address_pools::internal_routes(&state);
        return Ok(Json(config_with_routes(
            &device,
            &state.gateway,
            routes,
            None,
        )));
    }
    let node = installed_node(
        &state,
        &device.node_id,
        device.device_id,
        &device.public_key,
        device.config_version,
    )
    .map_err(server_error)?
    .ok_or_else(|| release_error(StatusCode::CONFLICT, "节点尚未确认安装"))?;
    let internal_cidrs = address_pools::internal_routes(&state);
    let mut assigned = config_with_routes(&device, &node.gateway, internal_cidrs.clone(), None);
    if let Some(id) = &device.entry_id {
        let entries = state
            .node_access_entries
            .read()
            .expect("access entry registry poisoned");
        let entry = entries
            .get(id)
            .filter(|entry| entry.node_id == device.node_id)
            .ok_or_else(|| release_error(StatusCode::CONFLICT, "设备接入入口已变更，请重新连接"))?;
        assigned.endpoint = entry.wireguard_endpoint.clone();
    }
    connection_config(
        &node,
        assigned,
        &internal_cidrs,
        device.split_route_source.as_deref(),
        client_geosite(&state, &node).map_err(server_error)?,
    )
    .map(Json)
    .map_err(server_error)
}

#[derive(Default, Deserialize)]
pub(super) struct ClientHeartbeatRequest {
    #[serde(default)]
    pub(super) traffic: Option<pmman_protocol::TrafficStats>,
    pub(super) public_key: Option<String>,
    pub(super) config_version: Option<u64>,
}

pub(super) async fn heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    body: axum::body::Bytes,
) -> Response {
    let Ok(principal) = authenticate(&state, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if body.len() > 4096 {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let input = if body.is_empty() {
        ClientHeartbeatRequest::default()
    } else {
        match serde_json::from_slice::<ClientHeartbeatRequest>(&body) {
            Ok(input) => input,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        }
    };
    // Do not let a late renewal resurrect a lease already past its deadline.
    if expire_client_leases(&state, Utc::now()).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let node_id = {
        let mut devices = state.devices.write().expect("device registry poisoned");
        let Some(existing) = devices
            .get_mut(&id)
            .filter(|device| device.status == "active" && device.user_id == principal.user_id)
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if (input.traffic.is_some()
            && (input.public_key.is_none() || input.config_version.is_none()))
            || input
                .public_key
                .as_ref()
                .is_some_and(|key| key != &existing.public_key)
            || input
                .config_version
                .is_some_and(|version| version != existing.config_version)
        {
            return StatusCode::CONFLICT.into_response();
        }
        let node_id = existing.node_id.clone();
        let mut next = devices.clone();
        if let Some(device) = next.get_mut(&id) {
            device.last_seen_at = Utc::now();
            if let Some(traffic) = input.traffic {
                device
                    .traffic
                    .accumulate(traffic.delta_since(device.session_traffic));
                device.session_traffic.retain_max(traffic);
            }
        }
        if persist_devices(&state, &next).is_err() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        *devices = next;
        node_id
    };
    let limit = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .get(&node_id)
        .map(|node| node.rate_limit)
        .unwrap_or_default();
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header("x-pmman-upload-mbps", limit.upload_mbps.to_string())
        .header("x-pmman-download-mbps", limit.download_mbps.to_string())
        .body(Body::empty())
        .expect("valid heartbeat response")
}

pub(super) fn expire_client_leases(state: &AppState, now: DateTime<Utc>) -> Result<(), String> {
    let deadline = now - Duration::seconds(CLIENT_AUTH_LEASE_SECONDS);
    if !state
        .devices
        .read()
        .expect("device registry poisoned")
        .values()
        .any(|d| !d.local_gateway() && d.status == "active" && d.last_seen_at <= deadline)
    {
        return Ok(());
    }
    let mut devices = state.devices.write().expect("device registry poisoned");
    let expired: Vec<_> = devices
        .values()
        .filter(|device| {
            !device.local_gateway() && device.status == "active" && device.last_seen_at <= deadline
        })
        .map(|device| device.device_id)
        .collect();
    if expired.is_empty() {
        return Ok(());
    }
    let mut next = devices.clone();
    for id in &expired {
        // Preserve the last genuine activity timestamp on timeout.
        next.get_mut(id).expect("lease disappeared").status = "revoked".into();
    }
    lifecycle::Revocation::new(&next, expired).commit(state)?;
    *devices = next;
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct RevokeRequest {
    pub(super) public_key: String,
}

pub(super) async fn revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<RevokeRequest>,
) -> StatusCode {
    let Ok(principal) = authenticate(&state, &headers) else {
        return StatusCode::UNAUTHORIZED;
    };
    let (device, node_id) = {
        let mut devices = state.devices.write().expect("device registry poisoned");
        let Some(existing) = devices.get(&id).cloned() else {
            return StatusCode::NOT_FOUND;
        };
        if existing.user_id != principal.user_id || existing.public_key != input.public_key {
            return StatusCode::FORBIDDEN;
        }
        if existing.status == "released" {
            return StatusCode::NO_CONTENT;
        }
        let mut next = devices.clone();
        let device = next.get_mut(&id).expect("device disappeared");
        device.status = "revoked".into();
        device.last_seen_at = Utc::now();
        let node_id = device.node_id.clone();
        if lifecycle::Revocation::new(&next, vec![id])
            .commit(&state)
            .is_err()
        {
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        *devices = next;
        (existing, node_id)
    };
    if device.local_gateway() {
        return lifecycle::cleanup_gateway(&state, &[id]);
    }
    let requested_at = Utc::now();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let cleaned = state
            .nodes
            .read()
            .expect("node registry poisoned")
            .get(&node_id)
            .is_some_and(|node| {
                node.last_seen_at >= requested_at
                    && node.cleanup_ok
                    && !node
                        .applied
                        .iter()
                        .any(|peer| peer.device_id == id || peer.public_key == input.public_key)
                    && !node
                        .sync_errors
                        .iter()
                        .any(|peer| peer.device_id == id || peer.public_key == input.public_key)
            });
        if cleaned {
            return StatusCode::NO_CONTENT;
        }
        if tokio::time::Instant::now() >= deadline {
            return StatusCode::ACCEPTED;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

pub(super) async fn admin_revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> StatusCode {
    if let Err(status) = require_admin(&state, &headers) {
        return status;
    }
    // Publish the revocation to durable storage before touching the gateway.
    // The old order returned early when `wg set ... remove` failed and left an
    // active device in PostgreSQL, so a master restart could resurrect it.
    let device = {
        let mut devices = state.devices.write().expect("device registry poisoned");
        let Some(existing) = devices.get(&id).cloned() else {
            return StatusCode::NOT_FOUND;
        };
        // Reconnects reuse a device ID. A stale administrator confirmation
        // must never disconnect a later generation of the same device.
        let mut expected = headers.get_all("x-pmman-expected-device-generation").iter();
        if let Some(value) = expected.next() {
            let current = format!("{}:{}", existing.config_version, existing.public_key);
            if expected.next().is_some() || value.as_bytes() != current.as_bytes() {
                return StatusCode::PRECONDITION_FAILED;
            }
        }
        // Released account-deletion history is terminal. Repeated historical
        // actions must not reserve a recycled address or resend old revocations.
        if existing.status == "released" {
            return StatusCode::NO_CONTENT;
        }
        let mut next = devices.clone();
        if let Some(device) = next.get_mut(&id) {
            device.status = "revoked".into();
            device.last_seen_at = Utc::now();
        }
        if lifecycle::Revocation::new(&next, vec![id])
            .commit(&state)
            .is_err()
        {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
        *devices = next;
        existing
    };
    if device.local_gateway() {
        return lifecycle::cleanup_gateway(&state, &[id]);
    }
    StatusCode::NO_CONTENT
}
