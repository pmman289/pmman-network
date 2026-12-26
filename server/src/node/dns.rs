//! Supervise the embedded resolver and its versioned policy.
use super::*;

/// The node delegates DNS classification and forwarding to the current Go
/// pmmandns build.  Keeping it as a child process makes the OpenWrt/mrouter
/// implementation the single DNS behavior used in production while the node
/// still owns its lifecycle and receives configuration from the master.
pub(super) struct PmmanDnsRuntime {
    process: Mutex<Option<std::process::Child>>,
    pub(super) geosite: Mutex<Option<pmman_protocol::GeositeConfig>>,
    config_hash: Mutex<Option<String>>,
    pub(super) last_sync_error: Mutex<Option<String>>,
}

#[derive(Serialize)]
struct PmmanDnsConfig {
    listen: Vec<String>,
    domestic_upstreams: Vec<String>,
    foreign_upstreams: Vec<String>,
    domestic_rules: Vec<String>,
    foreign_rules: Vec<String>,
    geosite_file: String,
    geosite_domestic: String,
    geosite_foreign: String,
    default_group: String,
    timeout_ms: u32,
    cache_size: u32,
    max_ttl: u32,
    negative_ttl: u32,
    #[serde(rename = "pmman_generation")]
    generation: String,
}

const EMBEDDED_PMMANDNS: &[u8] = include_bytes!("../../../vendor/pmmandns/pmmandns-linux-amd64");

impl Default for PmmanDnsRuntime {
    fn default() -> Self {
        Self {
            process: Mutex::new(None),
            geosite: Mutex::new(None),
            config_hash: Mutex::new(None),
            last_sync_error: Mutex::new(None),
        }
    }
}

impl PmmanDnsRuntime {
    pub(super) fn default_config_directory(config: &NodeConfig) -> PathBuf {
        PathBuf::from(&config.version_path)
            .parent()
            .map(|parent| parent.join("pmmandns-config"))
            .unwrap_or_else(|| PathBuf::from("/var/lib/pmman-node/pmmandns-config"))
    }

    #[cfg(test)]
    pub(super) fn new(_upstreams: Vec<String>) -> Result<Self, String> {
        Ok(Self::default())
    }

    pub(super) fn stop(&self) {
        let mut process = self.process.lock().unwrap();
        if let Some(mut child) = process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        *self.config_hash.lock().unwrap() = None;
    }

    fn ensure_binary(&self, config: &NodeConfig) -> Result<PathBuf, String> {
        let path = PathBuf::from(env::var("PMMAN_PMMANDNS_BINARY").unwrap_or_else(|_| {
            PathBuf::from(&config.version_path)
                .parent()
                .map(|parent| parent.join("pmmandns-bin"))
                .unwrap_or_else(|| PathBuf::from("/var/lib/pmman-node/pmmandns-bin"))
                .to_string_lossy()
                .into_owned()
        }));
        let expected = sha256_hex(EMBEDDED_PMMANDNS);
        let current = fs::read(&path).ok().map(|bytes| sha256_hex(&bytes));
        if current.as_deref() != Some(expected.as_str()) {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("无法创建 pmmandns 目录：{error}"))?;
            }
            let temporary = path.with_extension("new");
            fs::write(&temporary, EMBEDDED_PMMANDNS)
                .map_err(|error| format!("无法写入 pmmandns：{error}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755))
                    .map_err(|error| format!("无法设置 pmmandns 权限：{error}"))?;
            }
            fs::rename(&temporary, &path).map_err(|error| format!("无法激活 pmmandns：{error}"))?;
        }
        if !path.is_file() {
            return Err(format!("pmmandns 二进制不可用：{}", path.display()));
        }
        let _ = config;
        Ok(path)
    }

    pub(super) fn update(
        &self,
        config: &NodeConfig,
        network: &NodeNetworkConfig,
        _peers: &[ActiveNodePeer],
    ) -> Result<(), String> {
        network.validate_managed_dns()?;
        if !network.managed_dns_enabled() {
            self.stop();
            return Ok(());
        }
        let gateway_ips: HashSet<_> = [
            config.ipv4_address.as_deref(),
            config.ipv6_address.as_deref(),
        ]
        .into_iter()
        .filter_map(|v| v.and_then(host_address))
        .collect();
        let mut listen = Vec::new();
        for value in &network.dns_servers {
            let ip = value
                .parse::<std::net::IpAddr>()
                .map_err(|_| "pmmandns 监听地址无效".to_string())?;
            if !gateway_ips.contains(&ip) {
                return Err("pmmandns 监听地址必须是节点 WireGuard 网关地址".into());
            }
            let address = SocketAddr::new(ip, 53);
            let value = if ip.is_ipv6() {
                format!("[{ip}]:53")
            } else {
                address.to_string()
            };
            if !listen.contains(&value) {
                listen.push(value);
            }
        }
        if listen.is_empty() {
            return Err("pmmandns 需要至少一个节点 WireGuard 网关地址".into());
        }
        // A WireGuard interface can lose its addresses when it is quarantined
        // during lease reconciliation. Re-apply them before binding the Go
        // daemon so an IPv6 listener never races the interface recovery.
        let legacy = network.pmmandns_upstreams.clone();
        let domestic_upstreams = if network.pmmandns_domestic_upstreams.is_empty() {
            legacy.clone()
        } else {
            network.pmmandns_domestic_upstreams.clone()
        };
        let foreign_upstreams = if network.pmmandns_foreign_upstreams.is_empty() {
            legacy
        } else {
            network.pmmandns_foreign_upstreams.clone()
        };
        if domestic_upstreams.is_empty() || foreign_upstreams.is_empty() {
            return Err("pmmandns 必须同时配置国内和国外 DNS 上游".into());
        }
        for upstream in domestic_upstreams.iter().chain(foreign_upstreams.iter()) {
            let endpoint = pmman_protocol::dns::endpoint(upstream)
                .map_err(|_| format!("pmmandns 上游地址无效：{upstream}"))?;
            if gateway_ips.contains(&endpoint.ip()) {
                return Err("pmmandns 上游不能指向节点自身监听地址".into());
            }
        }

        let mut domestic_rules = network.pmmandns_domestic_rules.clone();
        let mut foreign_rules = network.pmmandns_foreign_rules.clone();
        for rule in &network.pmmandns_rules {
            let same_as = |group: &[String]| {
                !rule.upstreams.is_empty()
                    && rule.upstreams.len() == group.len()
                    && rule.upstreams.iter().all(|value| group.contains(value))
            };
            if same_as(&domestic_upstreams) {
                domestic_rules.push(rule.suffix.clone());
            } else if same_as(&foreign_upstreams) {
                foreign_rules.push(rule.suffix.clone());
            } else {
                return Err(format!(
                    "pmmandns 规则 {} 的上游必须归属国内或国外 DNS 组",
                    rule.suffix
                ));
            }
        }

        let (geosite_file, geosite_domestic, geosite_foreign, geosite_version) = self
            .geosite
            .lock()
            .unwrap()
            .as_ref()
            .map(|spec| {
                (
                    config.geosite_cache_path.to_string_lossy().into_owned(),
                    spec.domestic.clone(),
                    spec.foreign.clone(),
                    format!("{}:{}", spec.version, spec.sha256),
                )
            })
            .unwrap_or_default();
        if network.pmmandns_geosite.is_some() && geosite_file.is_empty() {
            return Err("geosite 尚未加载".into());
        }
        let directory = PathBuf::from(env::var("PMMAN_PMMANDNS_CONFIG_DIR").unwrap_or_else(|_| {
            Self::default_config_directory(config)
                .to_string_lossy()
                .into_owned()
        }));
        let domestic_rules_path = directory.join("domestic.txt");
        let foreign_rules_path = directory.join("foreign.txt");
        let default_group = match network
            .pmmandns_default_group
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "domestic" => "domestic",
            _ => "foreign",
        };
        let payload = PmmanDnsConfig {
            listen,
            domestic_upstreams,
            foreign_upstreams,
            domestic_rules: vec![domestic_rules_path.to_string_lossy().into_owned()],
            foreign_rules: vec![foreign_rules_path.to_string_lossy().into_owned()],
            geosite_file,
            geosite_domestic,
            geosite_foreign,
            default_group: default_group.into(),
            timeout_ms: 1200,
            cache_size: 4096,
            max_ttl: 86400,
            negative_ttl: 30,
            generation: geosite_version,
        };
        let bytes = serde_json::to_vec_pretty(&payload).map_err(|error| error.to_string())?;
        // The JSON contains rule-file paths, not their contents. Include both
        // generated rule files in the generation key so editing a master rule
        // actually restarts pmmandns instead of leaving the old matcher alive.
        let generation = serde_json::to_vec(&(&payload, &domestic_rules, &foreign_rules))
            .map_err(|e| e.to_string())?;
        let digest = sha256_hex(&generation);
        if *self.config_hash.lock().unwrap() == Some(digest.clone()) {
            let mut process = self.process.lock().unwrap();
            if let Some(child) = process.as_mut() {
                if child
                    .try_wait()
                    .map_err(|error| error.to_string())?
                    .is_none()
                {
                    return Ok(());
                }
            }
        }
        ensure_wireguard_addresses(config)?;
        let binary = self.ensure_binary(config)?;
        fs::create_dir_all(&directory)
            .map_err(|error| format!("无法创建 pmmandns 配置目录：{error}"))?;
        let config_path = directory.join("config.json");
        // A malformed policy must not stop a working resolver. Validate with
        // the same code and rule loader that will serve these requests.
        for (file, contents) in [
            (
                &domestic_rules_path,
                (domestic_rules.join("\n") + "\n").into_bytes(),
            ),
            (
                &foreign_rules_path,
                (foreign_rules.join("\n") + "\n").into_bytes(),
            ),
            (&config_path, bytes),
        ] {
            let tmp = file.with_extension("new");
            fs::write(&tmp, contents)
                .and_then(|_| fs::rename(&tmp, file))
                .map_err(|e| format!("无法保存 pmmandns 配置：{e}"))?;
        }
        let probe = kernel_output(
            Command::new(&binary)
                .arg("-check")
                .arg("-config")
                .arg(&config_path),
            config.command_deadline,
        )?;
        if !probe.status.success() {
            return Err("pmmandns 规则预检失败，保留原进程".into());
        }
        self.stop();
        let ready = directory.join(format!("ready-{}", Uuid::new_v4()));
        let mut child = Command::new(&binary)
            .env_remove("PMMAN_NODE_TOKEN")
            .arg("-config")
            .arg(&config_path)
            .arg("-ready-file")
            .arg(&ready)
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法启动 pmmandns：{e}"))?;
        let end = Instant::now() + Duration::from_secs(5);
        let deadline = config.command_deadline.map_or(end, |d| d.min(end));
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Err(format!("pmmandns 未能启动全部监听：{status}")),
                Err(e) => break Err(format!("pmmandns 状态读取失败：{e}")),
                Ok(None) if ready.is_file() => break Ok(()),
                Ok(None) if Instant::now() >= deadline => {
                    break Err("等待 pmmandns 监听就绪超时".into())
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        if let Err(e) = result {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(ready);
            return Err(e);
        }
        let _ = fs::remove_file(ready);
        *self.process.lock().unwrap() = Some(child);
        *self.config_hash.lock().unwrap() = Some(digest);
        println!("pmmandns listeners ready");
        Ok(())
    }

    pub(super) fn prepare_geosite(
        &self,
        config: &NodeConfig,
        spec: Option<&pmman_protocol::GeositeConfig>,
    ) -> Result<(), String> {
        let Some(spec) = spec else {
            *self.geosite.lock().unwrap() = None;
            return Ok(());
        };
        if self
            .geosite
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|loaded| loaded == spec)
        {
            return Ok(());
        }
        if spec.size == 0 || spec.size > pmman_protocol::geosite::MAX_FILE_SIZE as u64 {
            return Err("geosite 文件大小无效".into());
        }
        let bytes = fs::read(&config.geosite_cache_path)
            .ok()
            .filter(|bytes| bytes.len() as u64 == spec.size)
            .filter(|bytes| sha256_hex(bytes) == spec.sha256.to_ascii_lowercase())
            .or_else(|| {
                let response = master_agent()
                    .get(&format!(
                        "{}/v1/nodes/{}/geosite",
                        config.master_url, config.node_id
                    ))
                    .query("version", &spec.version)
                    .header("X-PMMAN-NODE-TOKEN", &config.node_token)
                    .call()
                    .ok()?;
                if !response.status().is_success() {
                    return None;
                }
                let bytes = response
                    .into_body()
                    .with_config()
                    .limit(pmman_protocol::geosite::MAX_FILE_SIZE as u64)
                    .read_to_vec()
                    .ok()?;
                (bytes.len() as u64 == spec.size
                    && sha256_hex(&bytes) == spec.sha256.to_ascii_lowercase())
                .then_some(bytes)
            })
            .ok_or_else(|| "geosite 文件下载或校验失败".to_string())?;
        for group in [&spec.domestic, &spec.foreign] {
            let names = group
                .split([',', ';', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            pmman_protocol::geosite::rules(&bytes, &names)
                .map_err(|_| "geosite 分类不存在或规则无效")?;
        }
        if let Some(parent) = config.geosite_cache_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建 geosite 缓存目录：{error}"))?;
        }
        let temporary = config.geosite_cache_path.with_extension("new");
        fs::write(&temporary, &bytes).map_err(|error| format!("无法写入 geosite 缓存：{error}"))?;
        fs::rename(&temporary, &config.geosite_cache_path)
            .map_err(|error| format!("无法替换 geosite 缓存：{error}"))?;
        *self.geosite.lock().unwrap() = Some(spec.clone());
        println!("geosite {} loaded for Go pmmandns", spec.version);
        Ok(())
    }
}

impl Drop for PmmanDnsRuntime {
    fn drop(&mut self) {
        if let Ok(process) = self.process.get_mut() {
            if let Some(mut child) = process.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}
