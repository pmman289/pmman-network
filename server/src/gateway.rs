//! Compatibility adapter for the original single-gateway deployment.
use super::*;

/// Stored with the device generation. A revoked peer keeps its interface
/// until the kernel confirms removal, independently of address ownership.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LegacyPeer {
    Installed(String),
    Removed,
}

#[derive(Clone)]
pub(super) struct GatewayConfig {
    pub(super) interface: Option<String>,
    pub(super) server_public_key: String,
    pub(super) endpoint: String,
    pub(super) wg_binary: String,
}

impl GatewayConfig {
    pub(super) fn available(&self) -> bool {
        self.interface.as_deref().is_some_and(|name| {
            validate_optional_linux_interface(Some(name)).is_ok_and(|v| v.as_deref() == Some(name))
        }) && valid_wireguard_key(&self.server_public_key)
            && valid_wireguard_endpoint(&self.endpoint)
            && !self.wg_binary.trim().is_empty()
    }
    pub(super) fn from_environment() -> Self {
        Self {
            interface: env::var("PMMAN_WG_INTERFACE")
                .ok()
                .filter(|value| !value.is_empty()),
            server_public_key: env::var("PMMAN_WG_SERVER_PUBLIC_KEY").unwrap_or_default(),
            endpoint: env::var("PMMAN_WG_ENDPOINT").unwrap_or_default(),
            wg_binary: env::var("PMMAN_WG_CLI").unwrap_or_else(|_| "wg".into()),
        }
    }
}

fn run_gateway(gateway: &GatewayConfig, args: &[&str]) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = Command::new(&gateway.wg_binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动 WireGuard 网关配置")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("WireGuard 网关拒绝了客户端 peer 配置".into()),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            _ => {
                // A process can exit between try_wait and kill. Always reap it.
                let _ = child.kill();
                child.wait().map_err(|_| "WireGuard 网关进程清理失败")?;
                return Err("WireGuard 网关操作超时".into());
            }
        }
    }
}

pub(super) fn add_gateway_peer(gateway: &GatewayConfig, device: &Device) -> Result<(), String> {
    let Some(interface) = &gateway.interface else {
        return Ok(());
    };
    let allowed_ips = format!("{}/32, {}/128", device.ipv4, device.ipv6);
    run_gateway(
        gateway,
        &[
            "set",
            interface,
            "peer",
            &device.public_key,
            "allowed-ips",
            &allowed_ips,
        ],
    )
}

pub(super) fn remove_gateway_peer(
    gateway: &GatewayConfig,
    interface: &str,
    public_key: &str,
) -> Result<(), String> {
    if gateway.interface.as_deref() != Some(interface)
        || validate_optional_linux_interface(Some(interface))?.as_deref() != Some(interface)
        || !valid_wireguard_key(public_key)
    {
        return Err("旧网关接口或设备公钥无效".into());
    }
    run_gateway(gateway, &["set", interface, "peer", public_key, "remove"])
}

/// The kernel and PostgreSQL cannot share a transaction. Install first, then
/// compensate every failure while the device write lock still serializes
/// reconnects. Only an active local peer can be restored.
pub(super) fn publish_peer<T>(
    previous: Option<&Device>,
    candidate: &Device,
    mut install: impl FnMut(&Device) -> Result<(), String>,
    mut remove: impl FnMut(&str) -> Result<(), String>,
    publish: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let old = previous.filter(|peer| peer.local_gateway() && peer.status == "active");
    let old_key = old.map(|peer| peer.public_key.as_str());
    let same_key = old_key == Some(&candidate.public_key);
    let result = (|| {
        install(candidate)?;
        if let Some(key) = old_key.filter(|_| !same_key) {
            remove(key)?;
        }
        publish()
    })();
    if result.is_err() {
        // A failed command may have partially applied. Undo the candidate
        // before restoring the old AllowedIPs, even if the key was reused.
        let removed = same_key || remove(&candidate.public_key).is_ok();
        let restored = old.is_none_or(|peer| install(peer).is_ok());
        if !removed || !restored {
            eprintln!(
                "{}",
                serde_json::json!({"event":"legacy_gateway_compensation_failed"})
            );
            return Err("旧网关回滚失败，请检查项目接口与授权状态".into());
        }
    }
    result
}
