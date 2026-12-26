//! Compatibility adapter for the original single-gateway deployment.
use super::*;

#[derive(Clone)]
pub(super) struct GatewayConfig {
    pub(super) interface: Option<String>,
    pub(super) server_public_key: String,
    pub(super) endpoint: String,
    pub(super) wg_binary: String,
}

impl GatewayConfig {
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
    run_gateway(gateway, &["set", interface, "peer", public_key, "remove"])
}
