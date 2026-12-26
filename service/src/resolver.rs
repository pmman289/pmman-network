//! Assemble the local resolver policy and verify downloaded domain data.
use super::*;

#[cfg(windows)]
pub(super) fn local_dns_servers() -> Vec<String> {
    let output = crate::command_output_timeout(hidden_command("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-DnsClientServerAddress -AddressFamily IPv4,IPv6 -ErrorAction SilentlyContinue).ServerAddresses | Where-Object { $_ -and $_ -notmatch '^127\\.' -and $_ -ne '::1' } | Sort-Object -Unique | ConvertTo-Json -Compress",
        ]),std::time::Duration::from_secs(5));
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let value = String::from_utf8_lossy(&output.stdout);
    let Ok(json) = serde_json::from_str::<serde_json::Value>(value.trim()) else {
        return Vec::new();
    };
    match json {
        serde_json::Value::String(server) => vec![server],
        serde_json::Value::Array(servers) => servers
            .into_iter()
            .filter_map(|server| server.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(not(windows))]
pub(super) fn local_dns_servers() -> Vec<String> {
    Vec::new()
}

pub(super) fn flush_system_dns_cache() {
    #[cfg(windows)]
    {
        match command_output_timeout(
            hidden_command("ipconfig.exe").arg("/flushdns"),
            std::time::Duration::from_secs(3),
        ) {
            Ok(output) if output.status.success() => {
                diagnostics::log("dns", "system_resolver_cache_flushed");
            }
            Ok(output) => diagnostics::log(
                "dns",
                &format!(
                    "system_resolver_cache_flush_failed={}",
                    TunnelManager::command_detail(&output)
                ),
            ),
            Err(error) => diagnostics::log(
                "dns",
                &format!("system_resolver_cache_flush_failed={error}"),
            ),
        }
    }
}

#[cfg(test)]
pub(super) fn merge_dns_servers(node_servers: &[String], local_servers: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for server in node_servers.iter().chain(local_servers.iter()) {
        if server.parse::<std::net::IpAddr>().is_ok() && !result.contains(server) {
            result.push(server.clone());
        }
    }
    result
}

pub(super) fn geosite_cache_path(spec: &pmman_protocol::GeositeConfig) -> PathBuf {
    diagnostics::log_directory().join(format!("geosite-{}.dat", spec.sha256.to_ascii_lowercase()))
}

pub(super) fn load_geosite(
    spec: &pmman_protocol::GeositeConfig,
    token: &str,
) -> Result<Vec<u8>, String> {
    if spec.size == 0
        || spec.size > pmman_protocol::geosite::MAX_FILE_SIZE as u64
        || spec.sha256.len() != 64
        || !spec.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || spec.version.is_empty()
        || !spec
            .version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err("主控返回的 geosite 元数据无效".into());
    }
    let path = geosite_cache_path(spec);
    let valid = |bytes: &[u8]| {
        bytes.len() as u64 == spec.size
            && format!("{:x}", Sha256::digest(bytes)) == spec.sha256.to_ascii_lowercase()
    };
    if let Ok(bytes) = fs::read(&path) {
        if valid(&bytes) {
            return Ok(bytes);
        }
    }
    let url = format!(
        "{}/v1/client/geosite?version={}",
        control_plane_url()?.trim_end_matches('/'),
        spec.version
    );
    let response = resource_agent()
        .get(&url)
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|error| format!("从主控下载 geosite 失败：{error}"))?;
    if response.status().as_u16() != 200 {
        return Err(format!("主控 geosite 下载失败：HTTP {}", response.status()));
    }
    let mut body = response.into_body();
    let bytes = body
        .with_config()
        .limit(pmman_protocol::geosite::MAX_FILE_SIZE as u64)
        .read_to_vec()
        .map_err(|error| format!("读取 geosite 文件失败：{error}"))?;
    if !valid(&bytes) {
        return Err("主控 geosite 文件大小或 SHA-256 校验失败".into());
    }
    for selectors in [&spec.domestic, &spec.foreign] {
        let selectors = selectors
            .split([',', ';', '\n'])
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>();
        pmman_protocol::geosite::rules(&bytes, &selectors)?;
    }
    fs::create_dir_all(diagnostics::log_directory()).map_err(|error| error.to_string())?;
    let temporary = path.with_extension(format!("dat-{}", uuid::Uuid::new_v4()));
    fs::write(&temporary, &bytes).map_err(|error| error.to_string())?;
    if path.exists() {
        fs::remove_file(&path).map_err(|error| error.to_string())?;
    }
    fs::rename(&temporary, &path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        error.to_string()
    })?;
    Ok(bytes)
}

pub(super) fn geosite_selectors(value: &str) -> Vec<&str> {
    value
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect()
}

pub(super) fn client_dns_policy(
    config: &DeviceConfig,
    local_dns: &[String],
    geosite_bytes: Option<&[u8]>,
) -> Result<pmman_protocol::dns::Policy, String> {
    let node_dns = config
        .dns_servers
        .iter()
        .map(|value| pmman_protocol::dns::endpoint(value))
        .collect::<Result<Vec<_>, _>>()?;
    let domestic_dns = local_dns
        .iter()
        .map(|value| pmman_protocol::dns::endpoint(value))
        .collect::<Result<Vec<_>, _>>()?;
    let mut rules = Vec::new();
    if let Some(policy) = &config.dns_policy {
        let mut seen = std::collections::HashSet::new();
        for (suffixes, upstreams) in [
            (&policy.domestic_rules, &domestic_dns),
            (&policy.foreign_rules, &node_dns),
        ] {
            for value in suffixes {
                if value.trim().is_empty() || value.trim().starts_with('#') {
                    continue;
                }
                let suffix = pmman_protocol::dns::normalize_suffix(value)?;
                if !seen.insert(suffix.clone()) {
                    return Err(format!("主控 DNS 分流规则重复：{suffix}"));
                }
                if upstreams.is_empty() {
                    return Err(format!("域名规则 {suffix} 对应的 DNS 上游不可用"));
                }
                rules.push((suffix, upstreams.clone()));
            }
        }
    }
    let geosite = match (&config.dns_policy, geosite_bytes) {
        (Some(policy), Some(bytes)) => {
            if domestic_dns.is_empty() {
                return Err("没有可用于国内域名的本机 DNS 服务器".into());
            }
            let spec = policy.geosite.as_ref().ok_or("缺少 geosite 配置")?;
            let domestic_rules =
                pmman_protocol::geosite::rules(bytes, &geosite_selectors(&spec.domestic))?;
            let foreign_rules =
                pmman_protocol::geosite::rules(bytes, &geosite_selectors(&spec.foreign))?;
            Some(Arc::new(pmman_protocol::geosite::Router::compile(&[
                (domestic_rules, domestic_dns.clone()),
                (foreign_rules, node_dns.clone()),
            ])?))
        }
        (Some(policy), None) if policy.geosite.is_some() => {
            return Err("缺少客户端 geosite 规则数据".into())
        }
        _ => None,
    };
    Ok(pmman_protocol::dns::Policy {
        primary: node_dns,
        fallback: Vec::new(),
        domestic_upstreams: domestic_dns,
        rules,
        allowed_sources: None,
        geosite,
    })
}
