//! Read the node bootstrap environment and validate routing inputs.
use super::*;

pub(super) fn host_address(value: &str) -> Option<std::net::IpAddr> {
    value.split('/').next()?.parse().ok()
}

pub(super) fn env_list(name: &str) -> Vec<String> {
    env::var(name)
        .unwrap_or_default()
        .split([',', ';', ' ', '\n', '\r', '\t'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

fn read_policy_file(path: &str) -> Result<String, String> {
    use std::io::Read;
    let max = pmman_protocol::control::MAX_NODE_CONFIG_BYTES;
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|file| file.take(max as u64 + 1).read_to_string(&mut text))
        .map_err(|error| format!("cannot read policy file {path}: {error}"))?;
    if text.len() > max {
        return Err(format!("policy file {path} exceeds {max} bytes"));
    }
    Ok(text)
}

pub(super) fn read_domain_rules(path: &str) -> Result<Vec<String>, String> {
    let text = read_policy_file(path)?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect())
}

pub(super) fn env_required(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("missing required environment variable {name}"))
}

pub(super) fn validate_master_url(value: &str) -> Result<(), String> {
    pmman_protocol::control::validate_base(value).map_err(str::to_owned)
}

pub(super) fn validate_route_table(value: &str) -> Result<String, String> {
    pmman_protocol::control::validate_return_table(value).map_err(str::to_owned)?;
    Ok(value.to_owned())
}

pub(super) fn host_route(value: &str, prefix: u8) -> Result<String, String> {
    // Accept only one family for each route.  Older persisted heartbeat
    // snapshots could contain both serialized host routes in one whitespace
    // field; selecting the family token here keeps cleanup idempotent while
    // the next authenticated snapshot replaces the stale value.
    let value = value
        .split_whitespace()
        .find(|candidate| {
            let address = candidate.split('/').next().unwrap_or_default();
            if prefix == 32 {
                address.parse::<Ipv4Addr>().is_ok()
            } else {
                address.parse::<Ipv6Addr>().is_ok()
            }
        })
        .unwrap_or(value);
    let (address, supplied_prefix) = value
        .split_once('/')
        .map_or((value, None), |(address, prefix)| (address, Some(prefix)));
    if supplied_prefix.is_some_and(|value| value.parse::<u8>().ok() != Some(prefix)) {
        return Err(format!("invalid host route {value}"));
    }
    if prefix == 32 {
        Ok(format!(
            "{}/32",
            address
                .parse::<Ipv4Addr>()
                .map_err(|_| format!("invalid IPv4 address {address}"))?
        ))
    } else {
        Ok(format!(
            "{}/{}",
            address
                .parse::<Ipv6Addr>()
                .map_err(|_| format!("invalid IPv6 address {address}"))?,
            prefix
        ))
    }
}

pub(super) fn split_routes_from_file(path: &str, ipv6: bool) -> Result<Vec<String>, String> {
    let content = read_policy_file(path)?;
    let mut routes = Vec::new();
    let mut seen = HashSet::new();
    for line in content.lines() {
        let line = line.trim();
        let candidate = if let Some(rest) = line.strip_prefix("route ") {
            rest.split_whitespace().next().unwrap_or_default()
        } else {
            line.split_whitespace().next().unwrap_or_default()
        }
        .trim_end_matches(';')
        .trim();
        if candidate.is_empty() || candidate.starts_with('#') || candidate.starts_with("//") {
            continue;
        }
        let Some((address, prefix)) = candidate.split_once('/') else {
            continue;
        };
        let prefix = prefix
            .parse::<u8>()
            .map_err(|_| format!("invalid prefix in split route file {path}: {candidate}"))?;
        let normalized = if ipv6 {
            if prefix > 128 {
                return Err(format!("invalid IPv6 route: {candidate}"));
            }
            let address = address
                .parse::<Ipv6Addr>()
                .map_err(|_| format!("invalid IPv6 route: {candidate}"))?;
            format!("{address}/{prefix}")
        } else {
            if prefix > 32 {
                return Err(format!("invalid IPv4 route: {candidate}"));
            }
            let address = address
                .parse::<Ipv4Addr>()
                .map_err(|_| format!("invalid IPv4 route: {candidate}"))?;
            format!("{address}/{prefix}")
        };
        if seen.insert(normalized.clone()) {
            routes.push(normalized);
        }
        let maximum = pmman_protocol::control::MAX_SPLIT_ROUTES_PER_FAMILY;
        if routes.len() > maximum {
            return Err(format!(
                "split route file {path} contains more than {maximum} prefixes"
            ));
        }
    }
    Ok(routes)
}

pub(super) fn optional_split_routes_from_file(
    path: Option<&str>,
    ipv6: bool,
) -> Result<Option<Vec<String>>, String> {
    let Some(path) = path else {
        return Ok(None);
    };
    let routes = split_routes_from_file(path, ipv6)?;
    Ok((!routes.is_empty()).then_some(routes))
}

pub(super) fn network_config(config: &NodeConfig) -> Result<NodeNetworkConfig, String> {
    let mut dns_servers: Vec<String> = [&config.dns_ipv4, &config.dns_ipv6]
        .into_iter()
        .filter_map(|dns| dns.clone())
        .collect();
    if dns_servers.is_empty()
        && (!config.pmmandns_upstreams.is_empty()
            || !config.pmmandns_domestic_upstreams.is_empty()
            || !config.pmmandns_foreign_upstreams.is_empty())
    {
        dns_servers = [
            config.ipv4_address.as_deref(),
            config.ipv6_address.as_deref(),
        ]
        .into_iter()
        .filter_map(|address| address.and_then(host_address))
        .map(|address| address.to_string())
        .collect();
    }
    Ok(NodeNetworkConfig {
        ipv4_split_routes: optional_split_routes_from_file(
            config.ipv4_split_routes_file.as_deref(),
            false,
        )?,
        ipv6_split_routes: optional_split_routes_from_file(
            config.ipv6_split_routes_file.as_deref(),
            true,
        )?,
        dns_servers,
        pmmandns_upstreams: config.pmmandns_upstreams.clone(),
        pmmandns_domestic_upstreams: config.pmmandns_domestic_upstreams.clone(),
        pmmandns_foreign_upstreams: config.pmmandns_foreign_upstreams.clone(),
        pmmandns_domestic_rules: config
            .pmmandns_domestic_rules_file
            .as_deref()
            .map(read_domain_rules)
            .transpose()?
            .unwrap_or_default(),
        pmmandns_foreign_rules: config
            .pmmandns_foreign_rules_file
            .as_deref()
            .map(read_domain_rules)
            .transpose()?
            .unwrap_or_default(),
        pmmandns_default_group: config.pmmandns_default_group.clone(),
        pmmandns_rules: Vec::new(),
        pmmandns_geosite: None,
        pmmandns_geosite_enabled: false,
        gateway_ipv4: config.ipv4_address.clone(),
        gateway_ipv6: config.ipv6_address.clone(),
    })
}

pub(super) fn endpoint_port(value: &str) -> Result<u16, String> {
    let port = value
        .rsplit_once(':')
        .map(|(_, port)| port)
        .ok_or_else(|| format!("invalid WireGuard endpoint: {value}"))?;
    let port = port
        .parse::<u16>()
        .map_err(|_| format!("invalid WireGuard endpoint port: {value}"))?;
    if port == 0 {
        return Err(format!("invalid WireGuard endpoint port: {value}"));
    }
    Ok(port)
}

pub(super) fn forward_table_name(id: &str, scope: &str) -> Result<String, String> {
    match scope {
        "" | "legacy" => Ok("pmman_network_port_forward".into()),
        "node" => Ok(format!(
            "pmman_network_pf_{}",
            &sha256_hex(id.as_bytes())[..16]
        )),
        _ => Err("PMMAN_PORT_FORWARD_SCOPE must be node or legacy".into()),
    }
}

fn validate_identity(id: &str, interface: &str, service: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("invalid PMMAN_NODE_ID".into());
    }
    if interface.is_empty()
        || interface.len() > 15
        || matches!(interface, "lo" | "." | "..")
        || interface.starts_with('-')
        || !interface
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err("invalid PMMAN_WG_INTERFACE".into());
    }
    if !service.starts_with("pmman")
        || service.len() > 200
        || !service
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'@'))
    {
        return Err("invalid project service name".into());
    }
    Ok(())
}

pub(super) fn config_from_environment() -> NodeConfig {
    let node_id = env_required("PMMAN_NODE_ID");
    let interface = env_required("PMMAN_WG_INTERFACE");
    let service_name = env_required("PMMAN_SERVICE_NAME");
    validate_identity(&node_id, &interface, &service_name).expect("invalid node identity");
    let forward_table = forward_table_name(
        &node_id,
        &env::var("PMMAN_PORT_FORWARD_SCOPE").unwrap_or_default(),
    )
    .expect("invalid forwarding scope");
    let probe_listen: SocketAddr = env_required("PMMAN_PROBE_LISTEN")
        .parse()
        .expect("invalid PMMAN_PROBE_LISTEN");
    let route_table = env::var("PMMAN_ROUTE_TABLE")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| validate_route_table(&value).expect("invalid PMMAN_ROUTE_TABLE"));
    let version_path = env::var("PMMAN_NODE_VERSION_FILE")
        .unwrap_or_else(|_| "/var/lib/pmman-node/version".into());
    // The version file is the authoritative runtime state. A binary may be
    // promoted to a node that already has a newer or older installed version,
    // and Cargo does not rebuild solely because a compile-time environment
    // value changed. Use the embedded version only for a first installation
    // with no local state yet.
    let release_version = fs::read_to_string(&version_path)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| option_env!("PMMAN_SERVER_VERSION").map(str::to_owned))
        .or_else(|| env::var("PMMAN_NODE_VERSION").ok());
    let binary_path = env::var("PMMAN_NODE_BINARY")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            env::current_exe()
                .ok()
                .map(|path| path.display().to_string())
        })
        .unwrap_or_else(|| "/opt/pmman/pmman-node".into());
    let wg_binary = env::var("PMMAN_WG_CLI").unwrap_or_else(|_| "wg".into());
    let nft_binary = env::var("PMMAN_NFT_CLI").unwrap_or_else(|_| "nft".into());
    let private_key_path = env::var("PMMAN_WG_PRIVATE_KEY_FILE")
        .unwrap_or_else(|_| "/var/lib/pmman-node/wireguard-private.key".into());
    let server_public_key = ensure_private_key(&wg_binary, &private_key_path)
        .expect("cannot create or read the node WireGuard private key");
    let wireguard_endpoint = env_required("PMMAN_WG_ENDPOINT");
    let listen_port = endpoint_port(&wireguard_endpoint).expect("invalid PMMAN_WG_ENDPOINT port");
    let master_url = env_required("PMMAN_MASTER_URL")
        .trim_end_matches('/')
        .to_owned();
    validate_master_url(&master_url).expect("invalid PMMAN_MASTER_URL");
    NodeConfig {
        node_id,
        forward_table,
        name: env_required("PMMAN_NODE_NAME"),
        probe_endpoint: env_required("PMMAN_PROBE_ENDPOINT"),
        wireguard_endpoint,
        region: env::var("PMMAN_NODE_REGION")
            .ok()
            .filter(|value| !value.is_empty()),
        master_url,
        node_token: env_required("PMMAN_NODE_TOKEN"),
        probe_listen,
        interface,
        private_key_path,
        bootstrap_addresses: Vec::new(),
        ipv4_address: env::var("PMMAN_WG_IPV4_ADDRESS")
            .ok()
            .filter(|value| !value.trim().is_empty()),
        ipv6_address: env::var("PMMAN_WG_IPV6_ADDRESS")
            .ok()
            .filter(|value| !value.trim().is_empty()),
        listen_port,
        server_public_key,
        wg_binary,
        nft_binary,
        command_deadline: None,
        route_table,
        ip_binary: env::var("PMMAN_IP_CLI").unwrap_or_else(|_| "ip".into()),
        ipv4_split_routes_file: env::var("PMMAN_IPV4_SPLIT_ROUTES_FILE")
            .ok()
            .filter(|value| !value.is_empty()),
        ipv6_split_routes_file: env::var("PMMAN_IPV6_SPLIT_ROUTES_FILE")
            .ok()
            .filter(|value| !value.is_empty()),
        dns_ipv4: env::var("PMMAN_DNS_IPV4")
            .ok()
            .filter(|value| !value.is_empty()),
        dns_ipv6: env::var("PMMAN_DNS_IPV6")
            .ok()
            .filter(|value| !value.is_empty()),
        pmmandns_upstreams: env::var("PMMAN_DNS_UPSTREAMS")
            .unwrap_or_default()
            .split([',', ';', ' ', '\n', '\r', '\t'])
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_owned())
            .collect(),
        pmmandns_domestic_upstreams: env_list("PMMAN_DNS_DOMESTIC_UPSTREAMS"),
        pmmandns_foreign_upstreams: env_list("PMMAN_DNS_FOREIGN_UPSTREAMS"),
        pmmandns_domestic_rules_file: env::var("PMMAN_DNS_DOMESTIC_RULES_FILE")
            .ok()
            .filter(|value| !value.trim().is_empty()),
        pmmandns_foreign_rules_file: env::var("PMMAN_DNS_FOREIGN_RULES_FILE")
            .ok()
            .filter(|value| !value.trim().is_empty()),
        pmmandns_default_group: env::var("PMMAN_DNS_DEFAULT_GROUP")
            .unwrap_or_else(|_| "foreign".into()),
        release_version,
        binary_path,
        version_path: version_path.clone(),
        geosite_cache_path: env::var("PMMAN_GEOSITE_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(&version_path).with_file_name("geosite.dat")),
        service_name,
    }
}

#[cfg(test)]
mod policy_capacity_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn file_and_api_split_routes_share_the_same_per_family_limit() {
        let root = env::temp_dir().join(format!("pmman-routes-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let path = root.join("routes");
        let maximum = pmman_protocol::control::MAX_SPLIT_ROUTES_PER_FAMILY;
        let mut writer = std::io::BufWriter::new(fs::File::create(&path).unwrap());
        for i in 0..maximum {
            writeln!(
                writer,
                "route {}/32 via test;",
                Ipv4Addr::from(0x08000000 + i as u32)
            )
            .unwrap();
        }
        writeln!(writer, "8.0.0.0/32").unwrap();
        writer.flush().unwrap();
        assert_eq!(
            split_routes_from_file(path.to_str().unwrap(), false)
                .unwrap()
                .len(),
            maximum
        );
        writeln!(writer, "192.0.2.33/32").unwrap();
        writer.flush().unwrap();
        assert!(split_routes_from_file(path.to_str().unwrap(), false).is_err());
        drop(writer);
        let file = fs::File::create(&path).unwrap();
        file.set_len(pmman_protocol::control::MAX_NODE_CONFIG_BYTES as u64 + 1)
            .unwrap();
        drop(file);
        assert!(read_policy_file(path.to_str().unwrap()).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
