//! Bearer-scoped HTTPS calls to the master. No HTTP calls are made to nodes.
use super::*;

#[derive(Deserialize)]
pub(super) struct ClientSettings {
    control_plane: String,
}

pub(super) fn control_plane_url() -> Result<String, String> {
    // A login and all subsequent requests belong to one process-long origin.
    // Operator configuration changes take effect at the next service start.
    static BASE: OnceLock<Result<String, String>> = OnceLock::new();
    BASE.get_or_init(read_control_plane_url).clone()
}

fn read_control_plane_url() -> Result<String, String> {
    let value = if let Ok(value) = env::var("PMMAN_CONTROL_PLANE") {
        value
    } else {
        let executable = env::current_exe().map_err(|error| error.to_string())?;
        let sibling = executable.with_file_name("pmman-client.json");
        let resource = executable
            .parent()
            .map(|directory| directory.join("resources").join("pmman-client.json"));
        let configured = fs::read_to_string(&sibling).or_else(|error| {
            resource
                .as_ref()
                .map(fs::read_to_string)
                .unwrap_or(Err(error))
        });
        match configured {
            Ok(text) => {
                serde_json::from_str::<ClientSettings>(&text)
                    .map_err(|error| format!("客户端配置文件无效：{error}"))?
                    .control_plane
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(
                    "未找到主控配置 pmman-client.json，请将配置文件放在客户端旁边，或设置 PMMAN_CONTROL_PLANE"
                        .into(),
                )
            }
            Err(error) => return Err(format!("无法读取客户端配置：{error}")),
        }
    };
    let value = value.trim().trim_end_matches('/');
    validate_control_plane_url(value)?;
    Ok(value.to_string())
}

pub(super) fn validate_control_plane_url(value: &str) -> Result<(), String> {
    pmman_protocol::control::validate_base(value).map_err(str::to_owned)
}

#[derive(serde::Serialize)]
pub(super) struct RegisterRequest<'a> {
    pub(super) node_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) entry_id: Option<&'a str>,
    pub(super) public_key: &'a str,
    pub(super) ipv4_mode: &'a str,
    pub(super) ipv6_mode: &'a str,
    pub(super) split_route_source: &'static str,
}

#[derive(Deserialize)]
pub(super) struct ControlPlaneError {
    pub(super) error: String,
}

#[derive(Serialize)]
pub(super) struct LoginRequest<'a> {
    username: &'a str,
    password: &'a str,
}

#[derive(Deserialize)]
pub(super) struct LoginResponse {
    token: String,
    user_id: String,
    username: String,
    role: String,
    #[serde(default)]
    allow_ipv4_global: bool,
    #[serde(default)]
    allow_ipv6_global: bool,
    #[serde(default)]
    allow_ipv4_split: bool,
    #[serde(default)]
    allow_ipv6_split: bool,
}

pub(super) fn control_plane_login(username: &str, password: &str) -> Result<AuthSession, String> {
    diagnostics::log("auth", "login_request");
    let response = control_agent()
        .post(&format!("{}/v1/auth/login", control_plane_url()?))
        .send_json(LoginRequest { username, password })
        .map_err(|error| format!("登录失败：网络请求未完成：{error}"))?;
    let status = response.status();
    let mut body = response.into_body();
    if !(200..300).contains(&status.as_u16()) {
        let detail = body
            .read_json::<ControlPlaneError>()
            .map(|error| error.error)
            .unwrap_or_else(|_| "控制面未返回详细错误".into());
        return Err(format!("登录失败：HTTP {status}；{detail}"));
    }
    body.read_json::<LoginResponse>()
        .map(|response| AuthSession {
            token: response.token,
            user_id: response.user_id,
            username: response.username,
            role: response.role,
            allow_ipv4_global: response.allow_ipv4_global,
            allow_ipv6_global: response.allow_ipv6_global,
            allow_ipv4_split: response.allow_ipv4_split,
            allow_ipv6_split: response.allow_ipv6_split,
        })
        .map_err(|error| format!("登录响应无效：{error}"))
}

pub(super) fn control_plane_logout(session: &AuthSession) -> Result<(), String> {
    let response = control_agent()
        .post(&format!("{}/v1/auth/logout", control_plane_url()?))
        .header("Authorization", &format!("Bearer {}", session.token))
        .send_empty()
        .map_err(|error| format!("退出控制面会话失败：{error}"))?;
    if response.status() == 204 || response.status() == 401 {
        Ok(())
    } else {
        Err(format!("退出控制面会话失败：HTTP {}", response.status()))
    }
}

pub(super) fn control_plane_change_password(
    session: &AuthSession,
    current_password: &str,
    new_password: &str,
) -> Result<(), String> {
    let response = control_agent()
        .post(&format!("{}/v1/auth/password", control_plane_url()?))
        .header("Authorization", &format!("Bearer {}", session.token))
        .send_json(serde_json::json!({
            "current_password": current_password,
            "new_password": new_password,
        }))
        .map_err(|error| format!("修改密码失败：网络请求未完成：{error}"))?;
    let status = response.status();
    if status == 204 {
        return Ok(());
    }
    let detail = response
        .into_body()
        .read_json::<ControlPlaneError>()
        .map(|error| error.error)
        .unwrap_or_else(|_| "控制面未返回详细错误".into());
    Err(format!("修改密码失败：HTTP {status}；{detail}"))
}

pub(super) fn control_plane_upload_diagnostics(
    session: &AuthSession,
    device_id: Option<&str>,
    bundle: Vec<u8>,
) -> Result<(String, usize), String> {
    let response = control_agent()
        .post(&format!("{}/v1/client/diagnostics", control_plane_url()?))
        .header("Authorization", &format!("Bearer {}", session.token))
        .header("Content-Type", "application/octet-stream")
        .header("X-Pmman-Client-Version", CLIENT_DISPLAY_VERSION)
        .header("X-Pmman-Device-Id", device_id.unwrap_or("unknown"))
        .send(bundle)
        .map_err(|error| format!("日志上报失败：网络请求未完成：{error}"))?;
    let status = response.status();
    let mut body = response.into_body();
    if !(200..300).contains(&status.as_u16()) {
        let detail = body
            .read_json::<ControlPlaneError>()
            .map(|error| error.error)
            .unwrap_or_else(|_| "主控未返回详细错误".into());
        return Err(format!("日志上报失败：HTTP {status}；{detail}"));
    }
    #[derive(Deserialize)]
    struct UploadResponse {
        report_id: String,
        received_bytes: usize,
    }
    body.read_json::<UploadResponse>()
        .map(|result| (result.report_id, result.received_bytes))
        .map_err(|error| format!("日志上报响应无效：{error}"))
}

pub(super) fn revoke_on_master(
    master_url: &str,
    token: &str,
    device_id: &str,
    public_key: &str,
) -> Result<(), String> {
    let response = control_agent()
        .post(&format!(
            "{}/v1/devices/{device_id}/revoke",
            master_url.trim_end_matches('/')
        ))
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(serde_json::json!({ "public_key": public_key }))
        .map_err(|error| error.to_string())?;
    revoke_status(response.status().as_u16())
}

fn revoke_status(status: u16) -> Result<(), String> {
    match status {
        204 => Ok(()),
        202 => Err("主控已受理撤销，仍在等待节点确认".into()),
        _ => Err(format!("控制面撤销设备失败：HTTP {status}")),
    }
}

pub(super) fn control_plane_heartbeat(
    master_url: &str,
    token: &str,
    device_id: &str,
    public_key: &str,
    config_version: u64,
    traffic: TrafficStats,
) -> Result<HeartbeatResult, String> {
    let response = control_agent()
        .post(&format!(
            "{}/v1/devices/{device_id}/heartbeat",
            master_url.trim_end_matches('/')
        ))
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(serde_json::json!({ "traffic": traffic, "public_key": public_key, "config_version": config_version }))
        .map_err(|error| format!("心跳请求未完成：{error}"))?;
    match heartbeat_status(response.status().as_u16())? {
        HeartbeatResult::Active(_) => {
            let upload_mbps = response
                .headers()
                .get("x-pmman-upload-mbps")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse().ok())
                .unwrap_or_default();
            let download_mbps = response
                .headers()
                .get("x-pmman-download-mbps")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse().ok())
                .unwrap_or_default();
            Ok(HeartbeatResult::Active(NodeRateLimit {
                upload_mbps,
                download_mbps,
            }))
        }
        HeartbeatResult::Revoked => Ok(HeartbeatResult::Revoked),
    }
}

pub(super) fn heartbeat_status(status: u16) -> Result<HeartbeatResult, String> {
    match status {
        204 => Ok(HeartbeatResult::Active(NodeRateLimit::default())),
        403 | 404 | 409 => Ok(HeartbeatResult::Revoked),
        401 => Err("主控 HTTP 401；登录会话已失效".into()),
        _ => Err(format!("主控 HTTP {status}；心跳暂不可用")),
    }
}

pub(super) fn control_plane_config(
    master_url: &str,
    token: &str,
    registration: &RegisterRequest<'_>,
    timeout: std::time::Duration,
) -> Result<DeviceConfig, connection_retry::AttemptError> {
    let RegisterRequest {
        node_id,
        ipv4_mode,
        ipv6_mode,
        ..
    } = registration;
    use connection_retry::AttemptError;
    diagnostics::log(
        "connection",
        &format!(
            "config_request node={} ipv4_mode={} ipv6_mode={}",
            node_id, ipv4_mode, ipv6_mode
        ),
    );
    let response = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .new_agent()
        .post(&format!(
            "{}/v1/client/connections",
            master_url.trim_end_matches('/')
        ))
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(registration)
        .map_err(|error| {
            AttemptError::Failed(format!("控制面注册失败：网络请求未完成：{error}"))
        })?;
    let status = response.status();
    let mut body = response.into_body();
    if !(200..300).contains(&status.as_u16()) {
        let detail = body
            .read_json::<ControlPlaneError>()
            .map(|error| error.error)
            .unwrap_or_else(|_| "控制面未返回详细错误".into());
        if connection_retry::cleanup_pending(status.as_u16(), &detail) {
            return Err(AttemptError::CleanupPending);
        }
        return Err(AttemptError::Failed(format!(
            "控制面注册失败：HTTP {status}；{detail}"
        )));
    }
    read_device_config(body).map_err(AttemptError::Failed)
}

fn read_device_config(mut body: ureq::Body) -> Result<DeviceConfig, String> {
    // A valid 50,000-suffix policy alone can exceed ureq's default limit.
    // Bound the combined node policy and additional address-pool routes.
    body.with_config()
        .limit(2 * pmman_protocol::control::MAX_NODE_CONFIG_BYTES as u64)
        .read_json::<DeviceConfig>()
        .map_err(|error| format!("控制面返回的 WireGuard 配置无效：{error}"))
}

pub(super) fn control_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(std::time::Duration::from_secs(12)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    })
}

pub(super) fn resource_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(std::time::Duration::from_secs(60)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    })
}

pub(super) struct Directory {
    pub nodes: Vec<NodeInfo>,
    pub grants: Option<pmman_protocol::control::TrafficGrants>,
}

pub(super) fn fetch_nodes(token: &str) -> Result<Vec<NodeInfo>, String> {
    fetch_directory(token).map(|directory| directory.nodes)
}

pub(super) fn fetch_directory(token: &str) -> Result<Directory, String> {
    let response = control_agent()
        .get(&format!("{}/v1/client/nodes", control_plane_url()?))
        .header(
            pmman_protocol::control::NETWORK_VIEW_HEADER,
            pmman_protocol::control::COMPACT_NETWORK_VIEW,
        )
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|error| format!("节点列表获取失败：{error}"))?;
    let status = response.status();
    let grants = response
        .headers()
        .get(pmman_protocol::control::MODES_HEADER)
        .map(|value| {
            let text = value.to_str().map_err(|_| "主控授权编码无效")?;
            pmman_protocol::control::TrafficGrants::parse(text)
        })
        .transpose()?;
    if !(200..300).contains(&status.as_u16()) {
        let detail = response
            .into_body()
            .with_config()
            .limit(32 * 1024)
            .read_json::<ControlPlaneError>()
            .ok()
            .map(|error| error.error)
            .filter(|error| !error.trim().is_empty())
            .unwrap_or_else(|| match status.as_u16() {
                401 => "登录会话已失效，请重新登录或等待自动恢复".into(),
                403 => "当前账户无权查看节点".into(),
                503 => "主控当前没有可用节点".into(),
                _ => "主控未返回详细错误".into(),
            });
        return Err(format!("主控 HTTP {}；{}", status.as_u16(), detail));
    }
    Ok(Directory {
        nodes: read_directory(response.into_body())?,
        grants,
    })
}

fn read_directory(mut body: ureq::Body) -> Result<Vec<NodeInfo>, String> {
    // Previous masters repeat the whole split policy per entry. Stream the
    // large legacy response with an explicit upper bound, discarding unused
    // fields as we parse, instead of holding the JSON as a second String.
    let mut nodes = body
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_json::<Vec<NodeInfo>>()
        .map_err(|error| format!("节点列表响应无效：{error}"))?;
    for node in &mut nodes {
        if node.physical_node_id.is_empty() {
            node.physical_node_id = node.node_id.clone();
        }
        if !node.node_healthy {
            node.node_healthy = node.healthy;
        }
    }
    Ok(nodes)
}

#[test]
fn legacy_directory_with_multiple_large_networks_keeps_only_entry_data() {
    let routes = "8.0.0.0/9,".repeat(550_000);
    let json = serde_json::json!([{
        "nodeId":"a","name":"A","wireguardEndpoint":"a.example:1234",
        "probeEndpoint":"a.example:1235","healthy":true,"network":{"old":routes}
    },{
        "nodeId":"b","name":"B","wireguardEndpoint":"b.example:1234",
        "probeEndpoint":"b.example:1235","healthy":true,"network":{"old":routes}
    }]);
    let data = serde_json::to_vec(&json).unwrap();
    assert!(data.len() > 10 * 1024 * 1024);
    let entries = read_directory(ureq::Body::builder().data(data)).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].physical_node_id, "b");
    assert!(serde_json::to_vec(&entries).unwrap().len() < 2048);
    assert!(read_directory(ureq::Body::builder().data(b"[{".to_vec())).is_err());
}

pub(super) fn control_plane_port_forward_entries(
    token: &str,
) -> Result<Vec<PortForwardEntryView>, String> {
    let response = control_agent()
        .get(&format!(
            "{}/v1/client/port-forwards/entries",
            control_plane_url()?
        ))
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|error| format!("入口列表获取失败：{error}"))?;
    let status = response.status();
    let text = response
        .into_body()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    if !(200..300).contains(&status.as_u16()) {
        let detail = serde_json::from_str::<ControlPlaneError>(&text)
            .map(|error| error.error)
            .unwrap_or_else(|_| "主控未返回详细错误".into());
        return Err(format!("主控 HTTP {}；{}", status.as_u16(), detail));
    }
    serde_json::from_str(&text).map_err(|error| format!("入口列表响应无效：{error}"))
}

pub(super) fn control_plane_port_forward_quota(token: &str) -> Result<PortForwardQuota, String> {
    let response = control_agent()
        .get(&format!(
            "{}/v1/client/port-forwards/quota",
            control_plane_url()?
        ))
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|error| format!("端口转发配额获取失败：{error}"))?;
    let status = response.status();
    let mut body = response.into_body();
    if !(200..300).contains(&status.as_u16()) {
        let detail = body
            .read_json::<ControlPlaneError>()
            .map(|error| error.error)
            .unwrap_or_else(|_| "主控未返回详细错误".into());
        return Err(format!("端口转发配额获取失败：HTTP {}；{}", status, detail));
    }
    body.read_json()
        .map_err(|error| format!("端口转发配额响应无效：{error}"))
}

pub(super) fn control_plane_port_forwards(token: &str) -> Result<Vec<PortForwardView>, String> {
    let response = control_agent()
        .get(&format!("{}/v1/client/port-forwards", control_plane_url()?))
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|error| format!("端口转发列表获取失败：{error}"))?;
    let status = response.status();
    let text = response
        .into_body()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    if !(200..300).contains(&status.as_u16()) {
        return Err(format!(
            "主控 HTTP {}；端口转发列表获取失败",
            status.as_u16()
        ));
    }
    serde_json::from_str(&text).map_err(|error| format!("端口转发列表响应无效：{error}"))
}

pub(super) fn control_plane_create_port_forward(
    token: &str,
    device_id: &str,
    entry_id: Option<String>,
    protocols: Vec<PortForwardProtocol>,
    target_port: u16,
) -> Result<PortForwardView, String> {
    let response = control_agent()
        .post(&format!("{}/v1/client/port-forwards", control_plane_url()?))
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(serde_json::json!({ "device_id": device_id, "entry_id": entry_id, "protocols": protocols, "target_port": target_port }))
        .map_err(|error| format!("创建端口转发失败：{error}"))?;
    let status = response.status();
    let mut body = response.into_body();
    if !(200..300).contains(&status.as_u16()) {
        let detail = body
            .read_json::<ControlPlaneError>()
            .map(|error| error.error)
            .unwrap_or_else(|_| "主控未返回详细错误".into());
        return Err(format!(
            "创建端口转发失败：HTTP {}；{}",
            status.as_u16(),
            detail
        ));
    }
    body.read_json()
        .map_err(|error| format!("端口转发响应无效：{error}"))
}

pub(super) fn control_plane_release_port_forward(
    token: &str,
    forward_id: &str,
) -> Result<(), String> {
    let response = control_agent()
        .delete(&format!(
            "{}/v1/client/port-forwards/{forward_id}",
            control_plane_url()?
        ))
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|error| format!("释放端口转发失败：{error}"))?;
    if (200..300).contains(&response.status().as_u16()) {
        Ok(())
    } else {
        Err(format!("释放端口转发失败：HTTP {}", response.status()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn queued_revocation_is_distinct_from_kernel_confirmation() {
        assert!(super::revoke_status(204).is_ok());
        assert!(super::revoke_status(202).unwrap_err().contains("等待节点"));
        assert!(super::revoke_status(503).is_err());
    }
}

#[test]
fn large_valid_device_policy_is_read_and_deduplicated_across_both_groups() {
    let long = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(54)
    );
    let suffixes: Vec<_> = (0..50_000).map(|n| format!("{n:05}.{long}")).collect();
    let payload = serde_json::to_vec(&serde_json::json!({
        "device_id": "fixture", "config_version": 2,
        "ipv4":"10.88.0.2/32", "ipv6":"fd88::2/128", "routes":[],
        "endpoint":"node.example:51820", "server_public_key":"fixture",
        "dns_servers":["192.0.2.53"],
        "dns_policy": pmman_protocol::ClientDnsPolicy { foreign_rules: suffixes, ..Default::default() }
    }))
    .unwrap();
    assert!(
        payload.len() > 10 * 1024 * 1024
            && payload.len() < pmman_protocol::control::MAX_NODE_CONFIG_BYTES
    );
    let mut config = read_device_config(ureq::Body::builder().data(payload)).unwrap();
    let policy = client_dns_policy(&config, &[], None).unwrap();
    assert_eq!(policy.rules.len(), 50_000);
    drop(policy);
    let dns = config.dns_policy.as_mut().unwrap();
    dns.domestic_rules.push(format!(
        "domain:{}",
        dns.foreign_rules.last().unwrap().to_ascii_uppercase()
    ));
    let error = client_dns_policy(&config, &["192.0.2.1".into()], None)
        .err()
        .unwrap();
    assert!(error.contains("重复"));
}
