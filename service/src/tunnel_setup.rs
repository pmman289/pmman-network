//! A master registration is borrowed until the *same generation* has a verified
//! handshake. Any intermediate failure revokes it and releases local resources.
use super::*;
use std::{net::IpAddr, path::Path, time::Duration};

pub(super) struct TunnelFile(PathBuf);

impl TunnelFile {
    #[cfg(windows)]
    fn create(name: &str, bytes: &[u8]) -> Result<Self, String> {
        use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr};
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::{
                Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SECURITY_ATTRIBUTES,
            },
            Storage::FileSystem::CreateDirectoryW,
        };
        let wide = |s: &OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<_>>();
        // WireGuard derives the service name from the file stem, so randomize
        // the directory, not the stem. The DACL applies at creation, before a
        // private key is written. Only SYSTEM and elevated administrators read it.
        let directory = env::temp_dir().join(format!("pmman-wg-{}", uuid::Uuid::new_v4()));
        let sddl = wide(OsStr::new("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
        let mut descriptor = ptr::null_mut();
        // SAFETY: all buffers are nul terminated. CreateDirectoryW consumes
        // the descriptor synchronously, which LocalFree then releases once.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            ) == 0
            {
                return Err(format!("无法保护隧道配置：{}", io::Error::last_os_error()));
            }
            let attrs = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let ok = CreateDirectoryW(wide(directory.as_os_str()).as_ptr(), &attrs);
            let error = io::Error::last_os_error();
            LocalFree(descriptor.cast());
            if ok == 0 {
                return Err(format!("无法创建专用隧道目录：{error}"));
            }
        }
        let owned = Self(directory.join(format!("{name}.conf")));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&owned.0)
            .map_err(|e| format!("创建隧道配置失败：{e}"))?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("写入隧道配置失败：{e}"))?;
        Ok(owned)
    }
}

impl Drop for TunnelFile {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.0) {
            if e.kind() != io::ErrorKind::NotFound {
                diagnostics::log("tunnel", "sensitive_config_remove_failed");
            }
        }
        if let Some(parent) = self.0.parent() {
            if let Err(e) = fs::remove_dir(parent) {
                if e.kind() != io::ErrorKind::NotFound {
                    diagnostics::log("tunnel", "temporary_directory_remove_failed");
                }
            }
        }
    }
}

pub(super) struct ReadyTunnel {
    pub file: TunnelFile,
    pub stop: Arc<AtomicBool>,
    pub proxy: node_proxy::NodeProxy,
    pub transport: Arc<p2p::Transport>,
    pub resolver: Option<pmman_protocol::dns::Forwarder>,
    pub details: SplitRouteDiagnostics,
    pub allowed_ips: Vec<String>,
    pub route_count: usize,
    pub dns_servers: Vec<String>,
}

pub(super) struct Setup<'a> {
    pub manager: &'a TunnelManager,
    pub config: &'a DeviceConfig,
    pub token: &'a str,
    pub public_key: &'a str,
    pub private_key: &'a str,
    pub listen_port: u16,
}

fn check_host(input: &str, ipv6: bool) -> bool {
    let (address, prefix) = input
        .split_once('/')
        .map_or((input, None), |(address, prefix)| (address, Some(prefix)));
    address
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.is_ipv6() == ipv6 && !ip.is_unspecified() && !ip.is_multicast())
        && prefix.is_none_or(|p| p == if ipv6 { "128" } else { "32" })
}

pub(super) fn validate_assignment(
    config: &DeviceConfig,
    node: &NodeInfo,
    modes: (&str, &str),
) -> Result<(), String> {
    use base64::Engine;
    if config
        .physical_node_id
        .as_deref()
        .is_some_and(|id| id != node_physical_id(node))
        || config
            .entry_id
            .as_deref()
            .is_some_and(|id| id != node_entry_id(node))
    {
        return Err("主控返回的节点或接入入口与选择不一致".into());
    }
    if config
        .endpoint
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
        || config.endpoint.is_empty()
        || config.endpoint.len() > 320
        || !base64::engine::general_purpose::STANDARD
            .decode(&config.server_public_key)
            .is_ok_and(|bytes| bytes.len() == 32 && bytes.iter().any(|b| *b != 0))
    {
        return Err("主控返回的 WireGuard 节点地址或公钥无效".into());
    }
    if !check_host(&config.ipv4, false)
        || !check_host(&config.ipv6, true)
        || uuid::Uuid::parse_str(&config.device_id).is_err()
        || config.config_version == 0
    {
        return Err("主控返回的双栈地址或设备身份无效".into());
    }
    if (config.ipv4_mode.as_str(), config.ipv6_mode.as_str()) != modes {
        return Err("主控下发的流量模式与请求不一致".into());
    }
    config.rate_limit.validate()
}

#[cfg(windows)]
fn start_dns(
    config: &DeviceConfig,
    token: &str,
    local: &[String],
) -> Result<Option<pmman_protocol::dns::Forwarder>, String> {
    use pmman_protocol::dns::{endpoint, Forwarder, Policy};
    if config.dns_servers.is_empty() {
        return Ok(None);
    }
    let policy = if let Some(settings) = &config.dns_policy {
        let bytes = settings
            .geosite
            .as_ref()
            .map(|spec| load_geosite(spec, token))
            .transpose()?;
        client_dns_policy(config, local, bytes.as_deref())?
    } else {
        Policy {
            primary: config
                .dns_servers
                .iter()
                .map(|v| endpoint(v))
                .collect::<Result<_, _>>()?,
            fallback: local
                .iter()
                .map(|v| endpoint(v))
                .collect::<Result<_, _>>()?,
            domestic_upstreams: Vec::new(),
            rules: Vec::new(),
            allowed_sources: None,
            geosite: None,
        }
    };
    Forwarder::start(
        &["127.0.0.2:53".parse().expect("static resolver address")],
        policy,
    )
    .map(Some)
}

#[cfg(windows)]
fn install_wireguard(path: &Path) -> Result<(), String> {
    let result = command_output_timeout(
        hidden_command(TunnelManager::wireguard_exe())
            .arg("/installtunnelservice")
            .arg(path),
        Duration::from_secs(8),
    )
    .map_err(|e| format!("无法启动 WireGuard 隧道安装器：{e}"))?;
    if result.status.success() {
        Ok(())
    } else {
        // A parser diagnostic can include raw configuration lines.
        Err(format!(
            "WireGuard 隧道安装失败（退出状态 {}），请检查本机运行时和管理员权限",
            result.status
        ))
    }
}

#[cfg(windows)]
impl Setup<'_> {
    pub fn install(&self) -> Result<ReadyTunnel, String> {
        let manager = self.manager;
        let config = self.config;
        let composed = compose_routes(config)?;
        let routes = route_manager::plan(
            &composed.routes,
            config.gateway_ipv4.as_deref(),
            config.gateway_ipv6.as_deref(),
            &config.ipv6_mode,
        )?;
        let allowed_ips = wireguard_allowed_ips(config, &composed.routes);
        for route in &allowed_ips {
            route_manager::RouteSpec::parse(route, 0)?;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let proxy = node_proxy::NodeProxy::start(
            &config.endpoint,
            self.listen_port,
            limiter::RateLimiter::new(config.rate_limit),
        )?;
        let mtu = decide_tunnel_mtu(proxy.remote_endpoint())?.mtu;
        let local_dns = local_dns_servers();
        let resolver = start_dns(config, self.token, &local_dns)
            .map_err(|e| format!("无法准备客户端 DNS 分流：{e}"))?;
        let dns_servers = if resolver.is_some() {
            vec!["127.0.0.2".to_owned()]
        } else {
            Vec::new()
        };
        let dns = if resolver.is_some() {
            "DNS = 127.0.0.2\n"
        } else {
            ""
        };
        let contents=format!("[Interface]\nPrivateKey = {}\nListenPort = {}\nMTU = {mtu}\nTable = off\nAddress = {}, {}\n{dns}\n[Peer]\nPublicKey = {}\nEndpoint = {}\nAllowedIPs = {}\nPersistentKeepalive = 1\n",
            self.private_key,self.listen_port,config.ipv4,config.ipv6,config.server_public_key,proxy.endpoint(),allowed_ips.join(", "));
        let file = TunnelFile::create(&manager.tunnel_name, contents.as_bytes())?;
        drop(contents);
        let mut attempts = 0;
        let install_ms = loop {
            install_wireguard(&file.0)?;
            let start = std::time::Instant::now();
            manager
                .routes
                .install_with_timeout(&routes, Duration::from_secs(120))?;
            let duration = start.elapsed().as_millis() as u64;
            match manager.wait_for_gateway(config, self.public_key, &proxy) {
                Ok(()) => break duration,
                Err(error) if attempts == 0 && error.contains("公钥与本次注册公钥不一致") =>
                {
                    attempts += 1;
                    // Replacing the interface drops routes, including Table=off
                    // managed routes. Reinstall them on the new index as well.
                    manager.routes.clear()?;
                    manager.uninstall_and_wait()?;
                }
                Err(error) => return Err(error),
            }
        };
        let transport = Arc::new(p2p::Transport::start(
            Arc::clone(&manager.p2p_enabled),
            Arc::clone(&stop),
            self.listen_port,
            proxy.gateway_limits(),
        )?);
        let details = composed
            .metadata
            .map(|m| SplitRouteDiagnostics {
                source: Some(split_routes::SOURCE.into()),
                version: Some(m.version.into()),
                snapshot: Some(m.generated_at.into()),
                ipv4_count: m.ipv4_count as u32,
                ipv6_count: m.ipv6_count as u32,
                install_ms,
            })
            .unwrap_or_default();
        flush_system_dns_cache();
        Ok(ReadyTunnel {
            file,
            stop,
            proxy,
            transport,
            resolver,
            details,
            allowed_ips,
            route_count: composed.routes.len(),
            dns_servers,
        })
    }
}
