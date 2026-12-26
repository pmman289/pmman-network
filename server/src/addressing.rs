//! Compatibility address pools and network settings. Schema 5 allocation lives in address_pools.
use super::*;

#[derive(Clone)]
pub(super) struct AddressPool {
    pub(super) ipv4_network: u32,
    pub(super) ipv4_prefix: u8,
    pub(super) ipv6_network: u128,
    pub(super) ipv6_prefix: u8,
}

impl AddressPool {
    pub(super) fn from_environment() -> Result<Self, String> {
        Self::from_cidrs(
            &env::var("PMMAN_IPV4_POOL").unwrap_or_else(|_| DEFAULT_IPV4_POOL.into()),
            &env::var("PMMAN_IPV6_POOL").unwrap_or_else(|_| DEFAULT_IPV6_POOL.into()),
        )
    }

    pub(super) fn from_cidrs(ipv4: &str, ipv6: &str) -> Result<Self, String> {
        let (ipv4_network, ipv4_prefix) = parse_ipv4_cidr(ipv4)?;
        let (ipv6_network, ipv6_prefix) = parse_ipv6_cidr(ipv6)?;
        if ipv4_prefix > 30 {
            return Err(
                "客户端 IPv4 地址池前缀必须为 /0 至 /30（排除网络、广播及网关地址）".into(),
            );
        }
        let ipv4_host_bits = 32 - ipv4_prefix;
        let ipv6_host_bits = 128 - ipv6_prefix;
        if ipv6_host_bits < ipv4_host_bits {
            return Err("IPv6 地址池容量不能小于 IPv4 地址池".into());
        }
        Ok(Self {
            ipv4_network,
            ipv4_prefix,
            ipv6_network,
            ipv6_prefix,
        })
    }

    pub(super) fn ipv4_cidr(&self) -> String {
        format!("{}/{}", Ipv4Addr::from(self.ipv4_network), self.ipv4_prefix)
    }

    pub(super) fn ipv6_cidr(&self) -> String {
        format!("{}/{}", Ipv6Addr::from(self.ipv6_network), self.ipv6_prefix)
    }

    pub(super) fn capacity(&self) -> u64 {
        self.total_addresses() - 3
    }

    pub(super) fn total_addresses(&self) -> u64 {
        1u64 << (32 - self.ipv4_prefix)
    }

    pub(super) fn usable_offset(&self, offset: u64) -> bool {
        // Offset zero is the subnet, one is reserved for the gateway, and the
        // final IPv4 address is the broadcast. IPv6 has no broadcast address.
        offset >= 2 && offset < self.total_addresses() - 1
    }

    pub(super) fn contains(&self, ipv4: &str, ipv6: &str) -> bool {
        let Ok(v4) = ipv4.parse::<Ipv4Addr>() else {
            return false;
        };
        let Ok(v6) = ipv6.parse::<Ipv6Addr>() else {
            return false;
        };
        let v4 = u32::from(v4);
        let v6 = u128::from(v6);
        let v4_mask = prefix_mask4(self.ipv4_prefix);
        let v6_mask = prefix_mask6(self.ipv6_prefix);
        (v4 & v4_mask) == self.ipv4_network
            && (v6 & v6_mask) == self.ipv6_network
            && self.usable_offset(u64::from(v4 - self.ipv4_network))
            && v6 - self.ipv6_network >= 2
    }

    pub(super) fn validate_pool_pair(&self, ipv4: &str, ipv6: &str) -> Result<(), String> {
        if ipv4.contains('/') || ipv6.contains('/') {
            return Err("固定地址必须填写单个 IPv4/IPv6 地址，不能带 CIDR 前缀".into());
        }
        let v4 = ipv4
            .parse::<Ipv4Addr>()
            .map_err(|_| format!("固定 IPv4 地址无效：{ipv4}"))?;
        let v6 = ipv6
            .parse::<Ipv6Addr>()
            .map_err(|_| format!("固定 IPv6 地址无效：{ipv6}"))?;
        let v4_value = u32::from(v4);
        let v6_value = u128::from(v6);
        if (v4_value & prefix_mask4(self.ipv4_prefix)) != self.ipv4_network {
            return Err(format!(
                "固定 IPv4 地址不在当前地址池 {} 内",
                self.ipv4_cidr()
            ));
        }
        if (v6_value & prefix_mask6(self.ipv6_prefix)) != self.ipv6_network {
            return Err(format!(
                "固定 IPv6 地址不在当前地址池 {} 内",
                self.ipv6_cidr()
            ));
        }
        let v4_offset = u64::from(v4_value - self.ipv4_network);
        if !self.usable_offset(v4_offset) {
            return Err("固定 IPv4 地址不能使用网络地址、网关地址或广播地址".into());
        }
        let v6_offset = v6_value - self.ipv6_network;
        if v6_offset < 2 || v6_offset >= u128::from(self.total_addresses()) {
            return Err("固定 IPv6 地址不能使用子网地址或网关地址".into());
        }
        Ok(())
    }

    pub(super) fn complete_pair(
        &self,
        ipv4: Option<&str>,
        ipv6: Option<&str>,
    ) -> Result<(String, String), String> {
        let (ipv4, ipv6) = match (ipv4, ipv6) {
            (Some(v4), Some(v6)) => (v4.to_string(), v6.to_string()),
            (Some(v4), None) => {
                let value = u32::from(v4.parse::<Ipv4Addr>().map_err(|_| "IPv4 地址格式无效")?);
                let offset = value
                    .checked_sub(self.ipv4_network)
                    .ok_or("IPv4 地址不在池内")?;
                let v6 = self
                    .ipv6_network
                    .checked_add(u128::from(offset))
                    .ok_or("IPv6 地址溢出")?;
                (v4.to_string(), Ipv6Addr::from(v6).to_string())
            }
            (None, Some(v6)) => {
                let value = u128::from(v6.parse::<Ipv6Addr>().map_err(|_| "IPv6 地址格式无效")?);
                let offset = value
                    .checked_sub(self.ipv6_network)
                    .and_then(|offset| u32::try_from(offset).ok())
                    .ok_or("无法按 IPv6 偏移推导 IPv4，请同时指定 IPv4")?;
                let v4 = self
                    .ipv4_network
                    .checked_add(offset)
                    .ok_or("无法推导 IPv4，请同时指定 IPv4")?;
                (Ipv4Addr::from(v4).to_string(), v6.to_string())
            }
            _ => return Err("没有指定地址".into()),
        };
        self.validate_pool_pair(&ipv4, &ipv6)?;
        Ok((
            ipv4.parse::<Ipv4Addr>().unwrap().to_string(),
            ipv6.parse::<Ipv6Addr>().unwrap().to_string(),
        ))
    }

    pub(super) fn allocate_dual(
        &self,
        used4: &HashSet<u32>,
        used6: &HashSet<u128>,
    ) -> Option<(String, String)> {
        // Map occupied IPv6 offsets into candidate IPv4 pairs. A manually
        // chosen pair may have different offsets; both must be excluded.
        let mut used = used4.clone();
        for address in used6 {
            if let Some(offset) = address
                .checked_sub(self.ipv6_network)
                .and_then(|n| u32::try_from(n).ok())
            {
                if let Some(v4) = self.ipv4_network.checked_add(offset) {
                    used.insert(v4);
                }
            }
        }
        self.allocate(&used)
    }

    pub(super) fn allocate(&self, used: &HashSet<u32>) -> Option<(String, String)> {
        let capacity = self.total_addresses();
        let last = capacity - 1;
        // Keep the historical .10 address for the default pool, then fill in order.
        let preferred = if capacity > 11 { 10 } else { 2 };
        for offset in preferred..last {
            if let Some(result) = self.address_at(offset, used) {
                return Some(result);
            }
        }
        for offset in 2..preferred.min(last) {
            if let Some(result) = self.address_at(offset, used) {
                return Some(result);
            }
        }
        None
    }

    pub(super) fn address_at(&self, offset: u64, used: &HashSet<u32>) -> Option<(String, String)> {
        if !self.usable_offset(offset) {
            return None;
        }
        let ipv4 = self.ipv4_network.checked_add(u32::try_from(offset).ok()?)?;
        if used.contains(&ipv4) {
            return None;
        }
        let ipv6 = self.ipv6_network.checked_add(u128::from(offset))?;
        Some((
            Ipv4Addr::from(ipv4).to_string(),
            Ipv6Addr::from(ipv6).to_string(),
        ))
    }
}

pub(super) fn default_address_mode() -> String {
    "automatic".into()
}

fn prefix_mask4(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    }
}

fn prefix_mask6(prefix: u8) -> u128 {
    if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - prefix)
    }
}

pub(super) fn parse_ipv4_cidr(value: &str) -> Result<(u32, u8), String> {
    let (address, prefix) = value
        .split_once('/')
        .ok_or_else(|| format!("IPv4 地址池格式无效：{value}"))?;
    let address = address
        .parse::<Ipv4Addr>()
        .map_err(|_| format!("IPv4 地址池地址无效：{address}"))?;
    let prefix = prefix
        .parse::<u8>()
        .map_err(|_| format!("IPv4 地址池前缀无效：{prefix}"))?;
    if prefix > 32 {
        return Err("IPv4 地址池前缀必须在 0 到 32 之间".into());
    }
    Ok((u32::from(address) & prefix_mask4(prefix), prefix))
}

pub(super) fn parse_ipv6_cidr(value: &str) -> Result<(u128, u8), String> {
    let (address, prefix) = value
        .split_once('/')
        .ok_or_else(|| format!("IPv6 地址池格式无效：{value}"))?;
    let address = address
        .parse::<Ipv6Addr>()
        .map_err(|_| format!("IPv6 地址池地址无效：{address}"))?;
    let prefix = prefix
        .parse::<u8>()
        .map_err(|_| format!("IPv6 地址池前缀无效：{prefix}"))?;
    if prefix > 128 {
        return Err("IPv6 地址池前缀必须在 0 到 128 之间".into());
    }
    Ok((u128::from(address) & prefix_mask6(prefix), prefix))
}

pub(super) fn user_fixed_pair(user: &UserAccount) -> Result<Option<(String, String)>, String> {
    match user.address_mode.as_str() {
        "automatic" => {
            if user
                .reserved_ipv4
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
                || user
                    .reserved_ipv6
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty())
            {
                return Err("自动分配模式不能保存固定地址".into());
            }
            Ok(None)
        }
        "fixed" => {
            let ipv4 = user
                .reserved_ipv4
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| "固定地址模式必须填写 IPv4 地址".to_string())?;
            let ipv6 = user
                .reserved_ipv6
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| "固定地址模式必须填写 IPv6 地址".to_string())?;
            Ok(Some(validate_manual_pair(ipv4, ipv6)?))
        }
        _ => Err("地址分配方式只能是 automatic 或 fixed".into()),
    }
}

fn validate_manual_pair(ipv4: &str, ipv6: &str) -> Result<(String, String), String> {
    if ipv4.contains('/') || ipv6.contains('/') {
        return Err("手动地址必须填写单个 IPv4/IPv6 地址，不能带 CIDR 前缀".into());
    }
    let v4 = ipv4
        .parse::<Ipv4Addr>()
        .map_err(|_| format!("手动 IPv4 地址无效：{ipv4}"))?;
    let v6 = ipv6
        .parse::<Ipv6Addr>()
        .map_err(|_| format!("手动 IPv6 地址无效：{ipv6}"))?;
    if v4.is_unspecified() || v4 == Ipv4Addr::new(255, 255, 255, 255) || v4.is_multicast() {
        return Err("手动 IPv4 地址必须是合法单播主机地址".into());
    }
    if v6.is_unspecified() || v6.is_multicast() {
        return Err("手动 IPv6 地址必须是合法单播主机地址".into());
    }
    Ok((v4.to_string(), v6.to_string()))
}

pub(super) fn user_lease(user: &UserAccount) -> Option<(String, String)> {
    let (v4, v6) = if user.address_mode == "fixed" {
        (&user.reserved_ipv4, &user.reserved_ipv6)
    } else {
        (&user.leased_ipv4, &user.leased_ipv6)
    };
    Some((v4.as_ref()?.clone(), v6.as_ref()?.clone()))
}

pub(super) fn address_occupancy(
    users: &HashMap<String, UserAccount>,
    devices: &HashMap<Uuid, Device>,
    exclude_user: Option<&str>,
) -> (HashSet<u32>, HashSet<u128>) {
    let mut used4 = HashSet::new();
    let mut used6 = HashSet::new();
    for user in users
        .values()
        .filter(|user| Some(user.user_id.as_str()) != exclude_user)
    {
        if let Some((v4, v6)) = user_lease(user) {
            if let Ok(v4) = v4.parse::<Ipv4Addr>() {
                used4.insert(u32::from(v4));
            }
            if let Ok(v6) = v6.parse::<Ipv6Addr>() {
                used6.insert(u128::from(v6));
            }
        }
    }
    for device in devices.values().filter(|device| {
        device.status != "released" && Some(device.user_id.as_str()) != exclude_user
    }) {
        if let Ok(v4) = device.ipv4.parse::<Ipv4Addr>() {
            used4.insert(u32::from(v4));
        }
        if let Ok(v6) = device.ipv6.parse::<Ipv6Addr>() {
            used6.insert(u128::from(v6));
        }
    }
    (used4, used6)
}

pub(super) fn address_conflict(
    pair: &(String, String),
    used4: &HashSet<u32>,
    used6: &HashSet<u128>,
) -> bool {
    pair.0
        .parse::<Ipv4Addr>()
        .is_ok_and(|ip| used4.contains(&u32::from(ip)))
        || pair
            .1
            .parse::<Ipv6Addr>()
            .is_ok_and(|ip| used6.contains(&u128::from(ip)))
}

fn insert_pool_occupancy(pool: &AddressPool, ipv4: &str, ipv6: &str, occupied: &mut HashSet<u32>) {
    if let Ok(address) = ipv4.parse::<Ipv4Addr>() {
        let value = u32::from(address);
        if (value & prefix_mask4(pool.ipv4_prefix)) == pool.ipv4_network
            && pool.usable_offset(u64::from(value - pool.ipv4_network))
        {
            occupied.insert(value);
        }
    }
    if let Ok(address) = ipv6.parse::<Ipv6Addr>() {
        let value = u128::from(address);
        if (value & prefix_mask6(pool.ipv6_prefix)) == pool.ipv6_network {
            let offset = value - pool.ipv6_network;
            if offset >= 2 && offset < u128::from(pool.total_addresses()) {
                if let Ok(offset) = u32::try_from(offset) {
                    if let Some(v4) = pool.ipv4_network.checked_add(offset) {
                        occupied.insert(v4);
                    }
                }
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct PoolSettings {
    pub(super) ipv4_pool: String,
    pub(super) ipv6_pool: String,
    pub(super) internal_cidrs: Vec<String>,
    pub(super) capacity: u64,
    pub(super) allocated: u64,
    pub(super) available: u64,
}

#[derive(Deserialize)]
pub(super) struct PoolSettingsRequest {
    pub(super) ipv4_pool: String,
    pub(super) ipv6_pool: String,
    #[serde(default)]
    pub(super) internal_cidrs: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NetworkSettings {
    pub(super) ipv4_pool: String,
    pub(super) ipv6_pool: String,
    pub(super) internal_cidrs: Vec<String>,
}

pub(super) fn persist_network_settings(
    state: &AppState,
    settings: &NetworkSettings,
) -> Result<(), String> {
    if let Some(database) = &state.database {
        let payload =
            serde_json::to_string(settings).map_err(|_| "网络配置编码失败".to_string())?;
        database.put_document("network_settings", &payload)?;
        return Ok(());
    }
    let Some(path) = &state.settings_store else {
        return Ok(());
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let temporary = parent.join(format!(".network-settings-{}.tmp", Uuid::new_v4()));
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir_all(parent)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temporary)?;
        serde_json::to_writer_pretty(&file, settings)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|_| "地址池与内网 CIDR 保存失败，请检查主控存储路径和权限".into())
}

pub(super) fn load_network_settings(state: &AppState) -> Result<(), String> {
    if let Some(database) = &state.database {
        let settings = match database.get_document("network_settings")? {
            Some(payload) => serde_json::from_str::<NetworkSettings>(&payload)
                .map_err(|_| "网络配置记录格式错误，拒绝回退到默认地址池")?,
            None => {
                let pool = state.pool.read().expect("address pool poisoned");
                let settings = NetworkSettings {
                    ipv4_pool: pool.ipv4_cidr(),
                    ipv6_pool: pool.ipv6_cidr(),
                    internal_cidrs: state
                        .internal_cidrs
                        .read()
                        .expect("internal route registry poisoned")
                        .clone(),
                };
                persist_network_settings(state, &settings)?;
                settings
            }
        };
        let pool = AddressPool::from_cidrs(&settings.ipv4_pool, &settings.ipv6_pool)?;
        let cidrs = normalize_internal_cidrs(settings.internal_cidrs.iter().map(String::as_str))?;
        *state.pool.write().expect("address pool poisoned") = pool;
        *state
            .internal_cidrs
            .write()
            .expect("internal route registry poisoned") = cidrs;
        return Ok(());
    }
    let Some(path) = &state.settings_store else {
        return Ok(());
    };
    let settings: NetworkSettings = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| "网络配置文件格式错误，拒绝回退到默认地址池")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let pool = state.pool.read().expect("address pool poisoned");
            return persist_network_settings(
                state,
                &NetworkSettings {
                    ipv4_pool: pool.ipv4_cidr(),
                    ipv6_pool: pool.ipv6_cidr(),
                    internal_cidrs: state
                        .internal_cidrs
                        .read()
                        .expect("internal route registry poisoned")
                        .clone(),
                },
            );
        }
        Err(_) => return Err("无法读取网络配置文件，拒绝回退到默认地址池".into()),
    };
    let pool = AddressPool::from_cidrs(&settings.ipv4_pool, &settings.ipv6_pool)?;
    let cidrs = normalize_internal_cidrs(settings.internal_cidrs.iter().map(String::as_str))?;
    *state.pool.write().expect("address pool poisoned") = pool;
    *state
        .internal_cidrs
        .write()
        .expect("internal route registry poisoned") = cidrs;
    Ok(())
}

pub(super) fn configured_internal_cidrs() -> Result<Vec<String>, String> {
    let raw = env::var("PMMAN_INTERNAL_CIDRS").ok();
    let values = raw
        .as_deref()
        .map(|value| value.split(',').map(str::trim).collect::<Vec<_>>())
        .unwrap_or_else(|| DEFAULT_INTERNAL_CIDRS.to_vec());
    normalize_internal_cidrs(values)
}

pub(super) fn normalize_internal_cidrs<'a, I>(values: I) -> Result<Vec<String>, String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let canonical = if value.contains(':') {
            let (network, prefix) = parse_ipv6_cidr(value)?;
            format!("{}/{}", Ipv6Addr::from(network), prefix)
        } else {
            let (network, prefix) = parse_ipv4_cidr(value)?;
            format!("{}/{}", Ipv4Addr::from(network), prefix)
        };
        if seen.insert(canonical.clone()) {
            result.push(canonical);
        }
    }
    if result.len() > 1000 {
        return Err("内网 CIDR 列表最多包含 1000 项".into());
    }
    if result.is_empty() {
        return Err("内网 CIDR 列表不能为空".into());
    }
    Ok(result)
}

pub(super) fn pool_settings(state: &AppState) -> PoolSettings {
    // Keep reserved addresses in the accounting even when the user has never
    // connected. A reservation must not make the pool look available to a
    // subsequent automatic allocation.
    let devices = state.devices.read().expect("device registry poisoned");
    let users = state.users.read().expect("user registry poisoned");
    if let Some(settings) = address_pools::compatibility_settings(state, &users, &devices) {
        return settings;
    }
    let pool = state.pool.read().expect("address pool poisoned");
    let mut allocated_addresses = HashSet::new();
    for device in devices
        .values()
        .filter(|device| device.status != "released")
    {
        insert_pool_occupancy(&pool, &device.ipv4, &device.ipv6, &mut allocated_addresses);
    }
    for user in users.values() {
        if let Some((ipv4, ipv6)) = user_lease(user) {
            insert_pool_occupancy(&pool, &ipv4, &ipv6, &mut allocated_addresses);
        }
    }
    let capacity = pool.capacity();
    PoolSettings {
        ipv4_pool: pool.ipv4_cidr(),
        ipv6_pool: pool.ipv6_cidr(),
        internal_cidrs: state
            .internal_cidrs
            .read()
            .expect("internal route registry poisoned")
            .clone(),
        capacity,
        allocated: allocated_addresses.len() as u64,
        available: capacity.saturating_sub(allocated_addresses.len() as u64),
    }
}

pub(super) async fn set_user_address_lease(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(username): Path<String>,
    Json(input): Json<UserAddressLeaseRequest>,
) -> Result<Json<UserSummary>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    if state
        .address_pools
        .read()
        .expect("address pools poisoned")
        .is_some()
    {
        return Err((
            StatusCode::CONFLICT,
            Json(ErrorResponse {
                error: "请使用双栈独立地址分配接口，旧接口不能修改多地址池策略".into(),
            }),
        ));
    }

    let address_mode = input.address_mode.trim().to_ascii_lowercase();
    let reserved_ipv4 = input
        .reserved_ipv4
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let reserved_ipv6 = input
        .reserved_ipv6
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if address_mode == "automatic" && (reserved_ipv4.is_some() || reserved_ipv6.is_some()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "自动分配模式不能同时填写固定地址".into(),
            }),
        ));
    }
    if address_mode != "automatic" && address_mode != "fixed" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "地址分配方式只能是 automatic 或 fixed".into(),
            }),
        ));
    }

    // A single lock order protects allocation, policy editing, and pool saves:
    // devices -> users -> pool. Hold the pool through persistence so a manual
    // reservation cannot be validated against a stale pool generation.
    let mut devices = state.devices.write().expect("device registry poisoned");
    let mut users = state.users.write().expect("user registry poisoned");
    let pool = state.pool.read().expect("address pool poisoned");
    let Some(existing) = users.get(&username).cloned() else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "用户不存在".into(),
            }),
        ));
    };
    let (used4, used6) = address_occupancy(&users, &devices, Some(&existing.user_id));
    let fixed_pair = if address_mode == "fixed" {
        let pair = if reserved_ipv4.is_some() || reserved_ipv6.is_some() {
            if reserved_ipv4.is_some() && reserved_ipv6.is_some() {
                validate_manual_pair(
                    reserved_ipv4.as_deref().unwrap(),
                    reserved_ipv6.as_deref().unwrap(),
                )
                .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?
            } else {
                // A single address can be selected from the pool and the
                // paired address is derived by offset. An arbitrary outside-
                // pool address must therefore be supplied as a complete pair.
                pool.complete_pair(reserved_ipv4.as_deref(), reserved_ipv6.as_deref())
                    .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?
            }
        } else {
            devices
                .values()
                .find(|device| device.user_id == existing.user_id)
                .map(|device| (device.ipv4.clone(), device.ipv6.clone()))
                .or_else(|| user_lease(&existing))
                .filter(|pair| {
                    pool.contains(&pair.0, &pair.1) && !address_conflict(pair, &used4, &used6)
                })
                .or_else(|| pool.allocate_dual(&used4, &used6))
                .ok_or_else(|| {
                    (
                        StatusCode::CONFLICT,
                        Json(ErrorResponse {
                            error: "地址池已耗尽，无法创建固定租约".into(),
                        }),
                    )
                })?
        };
        Some(pair)
    } else {
        None
    };

    if let Some(pair) = &fixed_pair {
        if address_conflict(pair, &used4, &used6) {
            return Err((
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: "固定地址已被其他用户或设备占用".into(),
                }),
            ));
        }
    }

    if let Some((ipv4, ipv6)) = &fixed_pair {
        if devices.values().any(|device| {
            device.user_id == existing.user_id
                && device.status == "active"
                && (device.ipv4 != *ipv4 || device.ipv6 != *ipv6)
        }) {
            return Err((
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: "用户存在活动连接，不能在线变更固定地址；请先断开连接".into(),
                }),
            ));
        }
    }

    let mut next = users.clone();
    let user = next.get_mut(&username).expect("user disappeared");
    user.address_mode = address_mode;
    user.reserved_ipv4 = fixed_pair.as_ref().map(|pair| pair.0.clone());
    user.reserved_ipv6 = fixed_pair.as_ref().map(|pair| pair.1.clone());
    let retained_pair = fixed_pair.clone().or_else(|| user_lease(&existing));
    user.leased_ipv4 = retained_pair.as_ref().map(|pair| pair.0.clone());
    user.leased_ipv6 = retained_pair.as_ref().map(|pair| pair.1.clone());
    let summary = user_summary(user);
    persist_users(&state, &next).map_err(server_error)?;
    *users = next;
    drop(users);

    if let Some((ipv4, ipv6)) = fixed_pair {
        let mut next_devices = devices.clone();
        for device in next_devices
            .values_mut()
            .filter(|device| device.user_id == existing.user_id && device.status != "active")
        {
            if device.ipv4 != ipv4 || device.ipv6 != ipv6 {
                device.ipv4 = ipv4.clone();
                device.ipv6 = ipv6.clone();
                device.config_version += 1;
            }
        }
        persist_devices(&state, &next_devices).map_err(server_error)?;
        *devices = next_devices;
    }
    Ok(Json(summary))
}

pub(super) async fn get_pool_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<PoolSettings>, StatusCode> {
    require_admin(&state, &headers)?;
    Ok(Json(pool_settings(&state)))
}

pub(super) async fn update_pool_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<PoolSettingsRequest>,
) -> Result<Json<PoolSettings>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| {
        (
            status,
            Json(ErrorResponse {
                error: "需要管理员权限".into(),
            }),
        )
    })?;
    if state
        .address_pools
        .read()
        .expect("address pools poisoned")
        .is_some()
    {
        return Err((
            StatusCode::CONFLICT,
            Json(ErrorResponse {
                error: "请使用地址池管理接口，旧接口不能覆盖多地址池配置".into(),
            }),
        ));
    }
    let pool = AddressPool::from_cidrs(&input.ipv4_pool, &input.ipv6_pool)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?;
    let devices = state.devices.read().expect("device registry poisoned");
    let users = state.users.read().expect("user registry poisoned");
    let mut current_pool = state.pool.write().expect("address pool poisoned");
    let mut current_cidrs = state
        .internal_cidrs
        .write()
        .expect("internal route registry poisoned");
    // Omitted CIDRs in older callers preserve the current list. An explicit
    // empty list is invalid, not an instruction to silently install defaults.
    let internal_cidrs = match input.internal_cidrs {
        Some(values) => normalize_internal_cidrs(values.iter().map(String::as_str))
            .map_err(|error| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error })))?,
        None => current_cidrs.clone(),
    };
    for user in users.values() {
        user_fixed_pair(user).map_err(|error| {
            (
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error: format!("用户 {} 的固定租约无效：{error}", user.username),
                }),
            )
        })?;
    }
    for device in devices.values() {
        if !pool.contains(&device.ipv4, &device.ipv6) {
            let automatic = users
                .values()
                .find(|user| user.user_id == device.user_id)
                .map(|user| user.address_mode == "automatic")
                .unwrap_or(true);
            if automatic && device.status == "active" {
                return Err((
                    StatusCode::CONFLICT,
                    Json(ErrorResponse {
                        error: format!(
                            "新地址池不包含用户 {} 的活动自动租约 {} / {}；请先断开连接",
                            device.username, device.ipv4, device.ipv6
                        ),
                    }),
                ));
            }
        }
    }
    // Persist the entire generation before publishing it in memory or
    // returning success. Serialize concurrent saves under these same locks.
    persist_network_settings(
        &state,
        &NetworkSettings {
            ipv4_pool: pool.ipv4_cidr(),
            ipv6_pool: pool.ipv6_cidr(),
            internal_cidrs: internal_cidrs.clone(),
        },
    )
    .map_err(server_error)?;
    *current_pool = pool;
    *current_cidrs = internal_cidrs;
    drop(current_cidrs);
    drop(current_pool);
    drop(users);
    drop(devices);
    Ok(Json(pool_settings(&state)))
}
