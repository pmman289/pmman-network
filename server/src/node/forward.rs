//! Reconcile ingress marks and per-node nftables transactions.
use super::*;

pub(super) fn nft_script(config: &NodeConfig, script: &str) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!(
        "pmman-network-nft-{}-{}.conf",
        std::process::id(),
        Uuid::new_v4()
    ));
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("cannot prepare nftables transaction: {e}"))?;
    if let Err(e) = file.write_all(script.as_bytes()) {
        let _ = fs::remove_file(&path);
        return Err(format!("cannot write nftables transaction: {e}"));
    }
    drop(file);
    let result = kernel_output(
        Command::new(&config.nft_binary).args(["-f", path.to_string_lossy().as_ref()]),
        config.command_deadline,
    );
    let _ = fs::remove_file(&path);
    let output = result?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

pub(super) fn ensure_nft_chain(config: &NodeConfig, family: &str) -> Result<(), String> {
    let table = format!("{family} {}", config.forward_table);
    let probe = kernel_output(
        Command::new(&config.nft_binary).args(["list", "table", family, &config.forward_table]),
        config.command_deadline,
    )?;
    if !probe.status.success() {
        nft_script(config, &format!(
            "add table {table}\nadd chain {table} prerouting {{ type nat hook prerouting priority dstnat; policy accept; }}\nadd chain {table} postrouting {{ type nat hook postrouting priority srcnat; policy accept; }}\n"
        ))?;
    }
    let chain = kernel_output(
        Command::new(&config.nft_binary).args([
            "list",
            "chain",
            family,
            &config.forward_table,
            "return_mark",
        ]),
        config.command_deadline,
    )?;
    if !chain.status.success() {
        // conntrack (-200) has associated the reply; route lookup has not run yet.
        nft_script(config, &format!("add chain {table} return_mark {{ type filter hook prerouting priority mangle; policy accept; }}\n"))?;
    }
    Ok(())
}

/// Return the address that Linux sees on ingress for a port-forward entry.
///
/// A public cloud address is often translated to the instance's private
/// address before the packet reaches the guest.  Matching the configured
/// public EIP in nftables therefore never matches on those nodes.  Prefer the
/// configured address when it is actually assigned locally (routed/public
/// IPv6 is common), otherwise use the source address selected by the kernel's
/// default route (the private address after cloud DNAT).
#[cfg(test)]
pub(super) fn nft_destination_address(
    config: &NodeConfig,
    listen_address: &str,
) -> Result<String, String> {
    let listen = listen_address
        .parse::<std::net::IpAddr>()
        .map_err(|_| format!("invalid listen address: {listen_address}"))?;
    let (family, route_destination, address_token) = if listen.is_ipv4() {
        ("-4", "1.1.1.1", "inet")
    } else {
        ("-6", "2001:4860:4860::8888", "inet6")
    };

    let addresses = kernel_output(
        Command::new(&config.ip_binary).args([family, "address", "show"]),
        config.command_deadline,
    )
    .map_err(|error| format!("cannot inspect local {family} addresses: {error}"))?;
    if addresses.status.success() {
        let address_text = String::from_utf8_lossy(&addresses.stdout);
        let local = address_text.split_whitespace().collect::<Vec<_>>();
        if local.windows(2).any(|pair| {
            pair[0] == address_token
                && pair[1]
                    .split('/')
                    .next()
                    .and_then(|value| value.parse::<std::net::IpAddr>().ok())
                    == Some(listen)
        }) {
            return Ok(listen.to_string());
        }
    }

    let route = kernel_output(
        Command::new(&config.ip_binary).args([family, "route", "get", route_destination]),
        config.command_deadline,
    )
    .map_err(|error| format!("cannot determine ingress {family} address: {error}"))?;
    if !route.status.success() {
        return Err(format!(
            "cannot determine ingress {family} address for {listen_address}"
        ));
    }
    let route_text = String::from_utf8_lossy(&route.stdout);
    let tokens = route_text.split_whitespace().collect::<Vec<_>>();
    let source = tokens
        .windows(2)
        .find(|pair| pair[0] == "src")
        .and_then(|pair| pair[1].parse::<std::net::IpAddr>().ok())
        .filter(|address| address.is_ipv4() == listen.is_ipv4())
        .ok_or_else(|| format!("kernel did not return an ingress {family} source address"))?;
    eprintln!(
        "port-forward listen address {listen_address} is not assigned locally; matching ingress address {source}"
    );
    Ok(source.to_string())
}

pub(super) fn target_route(config: &NodeConfig, address: &str) -> Result<(), String> {
    let family = if address.contains(':') { "-6" } else { "-4" };
    let output = kernel_output(
        Command::new(&config.ip_binary).args([family, "route", "get", address]),
        config.command_deadline,
    )?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("no route to client address {address}"))
    }
}

pub(super) fn validate_forward_snat_ipv4(value: &str) -> Result<String, String> {
    let address = value
        .parse::<std::net::Ipv4Addr>()
        .map_err(|_| "port-forward SNAT source must be an IPv4 host address".to_string())?;
    if address.is_unspecified() || address.is_multicast() || address.is_loopback() {
        return Err(
            "port-forward SNAT source cannot be unspecified, multicast, or loopback".into(),
        );
    }
    Ok(address.to_string())
}

pub(super) fn configured_wireguard_ipv4(config: &NodeConfig) -> Option<String> {
    config
        .ipv4_address
        .as_deref()
        .and_then(|value| value.split('/').next())
        .and_then(|value| validate_forward_snat_ipv4(value).ok())
}

/// Stop new connections independently per family, even when the routing
/// journal is unreadable or not enough lease time remains for a full rebuild.
/// Leave reply marks for already established connections intact.
pub(super) fn stop_new_forwards(config: &NodeConfig) {
    for family in ["ip", "ip6"] {
        let script = format!("flush chain {family} {} prerouting\n", config.forward_table);
        if let Err(error) = nft_script(config, &script) {
            if !error.contains("No such file or directory") {
                eprintln!("cannot quarantine {family} ingress: {error}");
            }
        }
    }
}

pub(super) fn reconcile_port_forwards(
    config: &NodeConfig,
    desired: &[NodePortForward],
    snat_ipv4: Option<&str>,
    report: &mut NodeHeartbeatRequest,
) -> bool {
    let effective_snat_ipv4 = match snat_ipv4 {
        Some(source) => validate_forward_snat_ipv4(source).map(Some),
        None => Ok(configured_wireguard_ipv4(config)),
    };
    let mut routing = match node_forward_routing::Routing::load(config) {
        Ok(value) => value,
        Err(error) => {
            for forward in desired {
                report.port_forward_errors.push(PortForwardSyncError {
                    forward_id: forward.forward_id.clone(),
                    config_version: forward.config_version,
                    error: error.clone(),
                });
            }
            eprintln!("port-forward return routing unavailable: {error}");
            // Stop new mappings if ownership/options cannot be validated.
            stop_new_forwards(config);
            return false;
        }
    };
    let mut prepared = Vec::with_capacity(desired.len());
    for forward in desired {
        let result = (|| {
            let listen = forward
                .listen_address
                .parse::<std::net::IpAddr>()
                .map_err(|_| "invalid listen address".to_string())?;
            let target = forward
                .target_address
                .parse::<std::net::IpAddr>()
                .map_err(|_| "invalid target address".to_string())?;
            if listen.is_ipv4() != target.is_ipv4() {
                return Err("listen and target address families differ".into());
            }
            if listen.is_ipv4() {
                match &effective_snat_ipv4 {
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        return Err("IPv4 port-forward SNAT source is not configured".into())
                    }
                    Err(error) => return Err(error.clone()),
                }
            }
            if forward.listen_port == 0 || forward.target_port == 0 {
                return Err("port must be between 1 and 65535".into());
            }
            if forward.protocols.is_empty() {
                return Err("protocol list is empty".into());
            }
            target_route(config, &forward.target_address)?;
            let ingress = node_forward_routing::discover(config, &forward.listen_address)?;
            let path = routing.prepare(config, ingress)?;
            Ok((forward, listen.is_ipv4(), path))
        })();
        match result {
            Ok(value) => prepared.push(value),
            Err(error) => report.port_forward_errors.push(PortForwardSyncError {
                forward_id: forward.forward_id.clone(),
                config_version: forward.config_version,
                error,
            }),
        }
    }
    // With cloud NAT, distinct advertised public addresses may map to the
    // same interface and local address. Quarantine every ambiguous mapping,
    // not whichever one happened to come last in the heartbeat.
    let mut sockets = HashMap::new();
    let mut conflicts = HashSet::new();
    for (forward, _, path) in &prepared {
        for protocol in &forward.protocols {
            let selector = (
                path.ingress.interface.clone(),
                path.ingress.local_address.parse::<std::net::IpAddr>().ok(),
                protocol.as_str(),
                forward.listen_port,
            );
            if let Some(first) = sockets.insert(selector, forward.forward_id.clone()) {
                conflicts.insert(first);
                conflicts.insert(forward.forward_id.clone());
            }
        }
    }
    prepared.retain(|(forward, _, _)| {
        if !conflicts.contains(&forward.forward_id) {
            return true;
        }
        report.port_forward_errors.push(PortForwardSyncError {
            forward_id: forward.forward_id.clone(),
            config_version: forward.config_version,
            error: "公网入口解析到同一物理监听地址，协议与端口冲突".into(),
        });
        false
    });
    let families = [true, false];
    let mut applied = Vec::new();
    let mut cleanup_ok = true;
    for ipv4 in families {
        let family = if ipv4 { "ip" } else { "ip6" };
        let family_forwards: Vec<_> = prepared
            .iter()
            .filter_map(|(forward, is_ipv4, path)| {
                (*is_ipv4 == ipv4).then_some((*forward, *is_ipv4, path))
            })
            .collect();
        // The desired snapshot is authoritative.  Even when one forward has
        // an invalid route, flush this node's project table so a released or
        // stale rule cannot continue accepting traffic.
        if let Err(error) = ensure_nft_chain(config, family) {
            eprintln!("cannot prepare {family} forwarding chains: {error}");
            cleanup_ok = false;
            for (forward, _, _) in family_forwards {
                report.port_forward_errors.push(PortForwardSyncError {
                    forward_id: forward.forward_id.clone(),
                    config_version: forward.config_version,
                    error: error.clone(),
                });
            }
            continue;
        }
        let table = format!("{family} {}", config.forward_table);
        let mut script = format!("flush chain {table} prerouting\nflush chain {table} postrouting\nflush chain {table} return_mark\n");
        script.push_str(&routing.reply_rules(family, &config.forward_table));
        let mut masqueraded = HashSet::new();
        for (forward, _, path) in &family_forwards {
            let target = if ipv4 {
                format!("{}:{}", forward.target_address, forward.target_port)
            } else {
                format!("[{}]:{}", forward.target_address, forward.target_port)
            };
            for protocol in &forward.protocols {
                let protocol = protocol.as_str();
                script.push_str(&format!("add rule {table} prerouting iifname \"{}\" {family} daddr {} {protocol} dport {} {} dnat to {}\n",
                    path.ingress.interface, path.ingress.local_address, forward.listen_port, routing.dnat_mark(path), target));
            }
            if masqueraded.insert(routing.mark(path)) {
                let source = if ipv4 {
                    effective_snat_ipv4.as_ref().ok().cloned().flatten()
                } else {
                    None
                };
                script.push_str(&routing.snat_rule(path, source.as_deref(), &config.forward_table));
            }
        }
        if let Err(error) = nft_script(config, &script) {
            eprintln!("cannot apply {family} forwarding rules: {error}");
            cleanup_ok = false;
            for (forward, _, _) in family_forwards {
                report.port_forward_errors.push(PortForwardSyncError {
                    forward_id: forward.forward_id.clone(),
                    config_version: forward.config_version,
                    error: error.clone(),
                });
            }
        } else {
            applied.extend(
                family_forwards
                    .into_iter()
                    .map(|(forward, _, _)| AppliedPortForward {
                        forward_id: forward.forward_id.clone(),
                        config_version: forward.config_version,
                    }),
            );
        }
    }
    let active_paths = prepared
        .iter()
        .map(|(_, _, path)| path.clone())
        .collect::<Vec<_>>();
    if cleanup_ok && routing.retained_rules() {
        if let Err(error) = routing.collect_unused(config, &active_paths) {
            eprintln!("port-forward return routing cleanup pending: {error}");
            cleanup_ok = false;
        }
    }
    report.applied_port_forwards = applied;
    if !desired.is_empty() || !report.port_forward_errors.is_empty() {
        eprintln!(
            "port-forward reconciliation: desired={} applied={} errors={}",
            desired.len(),
            report.applied_port_forwards.len(),
            report.port_forward_errors.len()
        );
        for error in &report.port_forward_errors {
            eprintln!(
                "port-forward {} v{} failed: {}",
                error.forward_id, error.config_version, error.error
            );
        }
    }
    cleanup_ok
}
