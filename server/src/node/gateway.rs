//! Manage only the dedicated WireGuard link, peer keys and return routes.
use super::*;
use std::io::Write;

pub(super) fn ensure_private_key(wg_binary: &str, path: &str) -> Result<String, String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let path = std::path::Path::new(path);
    let key = match fs::symlink_metadata(path) {
        Ok(info) if info.file_type().is_file() && info.len() <= 256 => {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("cannot protect WireGuard key: {e}"))?;
            fs::read_to_string(path).map_err(|e| format!("cannot read WireGuard key: {e}"))?
        }
        Ok(_) => return Err("WireGuard key must be a regular file of the expected size".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let output = kernel_output(Command::new(wg_binary).arg("genkey"), None)?;
            if !output.status.success() {
                return Err("WireGuard key generation failed".into());
            }
            let key =
                String::from_utf8(output.stdout).map_err(|_| "invalid WireGuard key output")?;
            if key.trim().len() != 44 {
                return Err("invalid WireGuard key length".into());
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            // Apply 0600 when creating the file, before any key bytes are written.
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .map_err(|e| format!("cannot create WireGuard key: {e}"))?;
            if let Err(e) = file.write_all(key.as_bytes()).and_then(|_| file.sync_all()) {
                drop(file);
                let _ = fs::remove_file(path);
                return Err(format!("cannot persist WireGuard key: {e}"));
            }
            key
        }
        Err(e) => return Err(format!("cannot inspect WireGuard key: {e}")),
    };
    let output = kernel_input(
        Command::new(wg_binary).arg("pubkey"),
        None,
        Some(key.trim().as_bytes()),
    )?;
    let public = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || public.len() != 44 {
        // stderr from a key parser may echo its input.
        return Err("cannot derive WireGuard public key".into());
    }
    Ok(public)
}

fn change_address(
    config: &NodeConfig,
    family: &str,
    operation: &str,
    address: &str,
) -> Result<(), String> {
    let output = kernel_output(
        Command::new(&config.ip_binary).args([
            family,
            "address",
            operation,
            address,
            "dev",
            &config.interface,
        ]),
        config.command_deadline,
    )?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        if operation == "del"
            && (detail.contains("Cannot assign requested address") || detail.contains("not found"))
        {
            return Ok(());
        }
        return Err(format!(
            "cannot {operation} WireGuard address {address}: {}",
            detail.trim()
        ));
    }
    Ok(())
}

pub(super) fn ensure_wireguard_addresses(config: &NodeConfig) -> Result<(), String> {
    for (family, address) in [("-4", &config.ipv4_address), ("-6", &config.ipv6_address)] {
        if let Some(address) = address {
            change_address(config, family, "replace", address)?;
        }
    }
    Ok(())
}

fn checked_address(value: &str, v6: bool) -> Result<(), String> {
    let ip = host_address(value).ok_or("invalid gateway")?;
    let max = if v6 { 128 } else { 32 };
    if ip.is_ipv6() != v6
        || ip.is_multicast()
        || ip.is_unspecified()
        || value
            .split_once('/')
            .is_some_and(|(_, n)| n.parse::<u8>().map_or(true, |n| n == 0 || n > max))
    {
        return Err("invalid WireGuard gateway family or prefix".into());
    }
    Ok(())
}

/// Validate both families before touching Linux. Publish a new configuration
/// only after all commands succeed, so interrupted changes will be retried.
pub(super) fn apply_master_gateway_addresses(
    config: &mut NodeConfig,
    network: &NodeNetworkConfig,
) -> Result<(), String> {
    let mut changes = Vec::new();
    for (family, previous, next) in [
        ("-4", &config.ipv4_address, &network.gateway_ipv4),
        ("-6", &config.ipv6_address, &network.gateway_ipv6),
    ] {
        if let Some(next) = next {
            checked_address(next, family == "-6")?;
            if previous.as_ref() != Some(next) {
                changes.push((family, previous.clone(), next.clone()));
            }
        }
    }
    for (i, (family, old, next)) in changes.iter().enumerate() {
        let result = change_address(config, family, "replace", next).and_then(|_| {
            if let Some(old) = old {
                if host_address(old) != host_address(next) {
                    change_address(config, family, "del", old)?;
                }
            }
            Ok(())
        });
        if let Err(error) = result {
            for (rollback_family, old, new) in changes[..=i].iter().rev() {
                if let Err(e) = change_address(config, rollback_family, "del", new) {
                    eprintln!("gateway cleanup pending: {e}")
                }
                if let Some(old) = old {
                    if let Err(e) = change_address(config, rollback_family, "replace", old) {
                        eprintln!("gateway restoration pending: {e}")
                    }
                }
            }
            return Err(error);
        }
    }
    if let Some(address) = &network.gateway_ipv4 {
        config.ipv4_address = Some(address.clone())
    }
    if let Some(address) = &network.gateway_ipv6 {
        config.ipv6_address = Some(address.clone())
    }
    Ok(())
}

pub(super) fn ensure_wireguard_interface(config: &NodeConfig) -> Result<(), String> {
    for (address, v6) in [(&config.ipv4_address, false), (&config.ipv6_address, true)] {
        if let Some(address) = address {
            checked_address(address, v6)?;
        }
    }
    let ip = |args: &[&str]| {
        kernel_output(
            Command::new(&config.ip_binary).args(args),
            config.command_deadline,
        )
    };
    let name = &config.interface;
    let existing = ip(&["link", "show", "dev", name])?.status.success();
    if existing {
        // A familiar interface name is not proof of ownership. Older releases
        // have no alias marker, but already use the same persisted private key.
        let public_key = kernel_output(
            Command::new(&config.wg_binary).args(["show", name, "public-key"]),
            None,
        )?;
        if !public_key.status.success() {
            return Err("configured interface is not a WireGuard link".into());
        }
        if String::from_utf8_lossy(&public_key.stdout).trim() != config.server_public_key {
            return Err(
                "refusing to modify an existing WireGuard interface with a different identity"
                    .into(),
            );
        }
    } else if !ip(&["link", "add", "dev", name, "type", "wireguard"])?
        .status
        .success()
    {
        return Err("cannot create WireGuard interface".into());
    }
    let result = configure_wireguard_interface(config);
    if !existing
        && result.is_err()
        && !ip(&["link", "del", "dev", name]).is_ok_and(|o| o.status.success())
    {
        eprintln!("could not remove newly created WireGuard interface after startup failure");
    }
    result
}

fn configure_wireguard_interface(config: &NodeConfig) -> Result<(), String> {
    let name = &config.interface;
    // Never briefly forward retained peers on restart.
    if !kernel_output(
        Command::new(&config.ip_binary).args(["link", "set", "dev", name, "mtu", "1380", "down"]),
        config.command_deadline,
    )?
    .status
    .success()
    {
        return Err("cannot quarantine WireGuard interface".into());
    }
    if !kernel_output(
        Command::new(&config.wg_binary).args([
            "set",
            name,
            "private-key",
            &config.private_key_path,
            "listen-port",
            &config.listen_port.to_string(),
        ]),
        None,
    )?
    .status
    .success()
    {
        return Err("cannot configure WireGuard interface".into());
    }
    ensure_wireguard_addresses(config)
}

pub(super) fn add_gateway_peer(
    config: &NodeConfig,
    public_key: &str,
    ipv4: &str,
    ipv6: &str,
) -> Result<(), String> {
    let allowed_ips = format!("{}, {}", host_route(ipv4, 32)?, host_route(ipv6, 128)?);
    let output = kernel_output(
        Command::new(&config.wg_binary).args([
            "set",
            &config.interface,
            "peer",
            public_key,
            "allowed-ips",
            &allowed_ips,
        ]),
        config.command_deadline,
    )
    .map_err(|error| format!("cannot execute WireGuard: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().into())
    }
}

pub(super) fn remove_gateway_peer(config: &NodeConfig, public_key: &str) -> Result<(), String> {
    let output = kernel_output(
        Command::new(&config.wg_binary).args([
            "set",
            &config.interface,
            "peer",
            public_key,
            "remove",
        ]),
        config.command_deadline,
    )
    .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().into())
    }
}

pub(super) fn run_route_command(
    config: &NodeConfig,
    family: &str,
    operation: &str,
    route: &str,
    tolerate_missing: bool,
) -> Result<(), String> {
    let Some(table) = &config.route_table else {
        return Ok(());
    };
    let mut command = Command::new(&config.ip_binary);
    command.args([
        family,
        "route",
        operation,
        route,
        "dev",
        &config.interface,
        "table",
        table,
    ]);
    // BIRD intentionally ignores Linux link-scope routes.  Return routes in
    // the dedicated table are meant to be advertised through OSPF, so install
    // them with global scope while keeping the table itself isolated.
    if operation == "replace" {
        command.args(["scope", "global"]);
    }
    let output = kernel_output(&mut command, config.command_deadline)
        .map_err(|error| format!("cannot execute ip route command: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if tolerate_missing {
        let lower = detail.to_ascii_lowercase();
        if lower.contains("no such file")
            || lower.contains("no such process")
            || lower.contains("not found")
        {
            return Ok(());
        }
    }
    Err(if detail.is_empty() {
        format!("ip route command failed for {route}")
    } else {
        detail
    })
}

pub(super) fn run_return_rule_command(
    config: &NodeConfig,
    family: &str,
    operation: &str,
    route: &str,
    tolerate_missing: bool,
) -> Result<(), String> {
    let Some(table) = &config.route_table else {
        return Ok(());
    };
    let output = kernel_output(
        Command::new(&config.ip_binary).args([
            family,
            "rule",
            operation,
            "priority",
            PMMAN_RETURN_RULE_PRIORITY,
            "to",
            route,
            "table",
            table,
        ]),
        config.command_deadline,
    )?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let lower = detail.to_ascii_lowercase();
    if operation == "add" && lower.contains("file exists") {
        return Ok(());
    }
    if tolerate_missing
        && (lower.contains("no such file")
            || lower.contains("no such process")
            || lower.contains("not found"))
    {
        return Ok(());
    }
    Err(if detail.is_empty() {
        format!("ip rule command failed for {route}")
    } else {
        detail
    })
}

pub(super) fn route_requires_link_up(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("device for nexthop is not up")
}

pub(super) fn sync_routes(config: &NodeConfig, peer: &PeerState) -> Result<(), String> {
    if config.route_table.is_none() {
        return Ok(());
    }
    let ipv4 = host_route(&peer.ipv4, 32)?;
    let ipv6 = host_route(&peer.ipv6, 128)?;
    let mut raised_for_recovery = false;
    let mut install_route = |family: &str, route: &str| -> Result<(), String> {
        match run_route_command(config, family, "replace", route, false) {
            Ok(()) => Ok(()),
            Err(error) if route_requires_link_up(&error) && !raised_for_recovery => {
                // A fresh authorized snapshot may arrive while the node is
                // quarantined. Linux refuses a route whose device is down;
                // bring up only this dedicated interface, then retry the
                // exact route. Any later failure is rolled back by the
                // caller, so no stale authorization is exposed.
                set_gateway_up(config, true)?;
                raised_for_recovery = true;
                run_route_command(config, family, "replace", route, false)
            }
            Err(error) => Err(error),
        }
    };
    if let Err(error) = install_route("-4", &ipv4) {
        if raised_for_recovery {
            let _ = set_gateway_up(config, false);
        }
        return Err(format!(
            "failed to install IPv4 return route {ipv4}: {error}"
        ));
    }
    if let Err(error) = install_route("-6", &ipv6) {
        let _ = run_route_command(config, "-4", "del", &ipv4, true);
        if raised_for_recovery {
            let _ = set_gateway_up(config, false);
        }
        return Err(format!(
            "failed to install IPv6 return route {ipv6}: {error}"
        ));
    }
    if let Err(error) = run_return_rule_command(config, "-4", "add", &ipv4, false) {
        let _ = run_route_command(config, "-6", "del", &ipv6, true);
        let _ = run_route_command(config, "-4", "del", &ipv4, true);
        return Err(format!(
            "failed to install IPv4 return policy for {ipv4}: {error}"
        ));
    }
    if let Err(error) = run_return_rule_command(config, "-6", "add", &ipv6, false) {
        let _ = run_return_rule_command(config, "-4", "del", &ipv4, true);
        let _ = run_route_command(config, "-6", "del", &ipv6, true);
        let _ = run_route_command(config, "-4", "del", &ipv4, true);
        return Err(format!(
            "failed to install IPv6 return policy for {ipv6}: {error}"
        ));
    }
    Ok(())
}

pub(super) fn remove_routes(config: &NodeConfig, peer: &PeerState) -> Result<(), String> {
    if config.route_table.is_none() {
        return Ok(());
    }
    let mut errors = Vec::new();
    if !peer.ipv4.is_empty() {
        let ipv4 = host_route(&peer.ipv4, 32)?;
        if let Err(error) = run_return_rule_command(config, "-4", "del", &ipv4, true) {
            errors.push(format!("IPv4 policy {ipv4}: {error}"));
        }
        if let Err(error) = run_route_command(config, "-4", "del", &ipv4, true) {
            errors.push(format!("IPv4 {ipv4}: {error}"));
        }
    }
    if !peer.ipv6.is_empty() {
        let ipv6 = host_route(&peer.ipv6, 128)?;
        if let Err(error) = run_return_rule_command(config, "-6", "del", &ipv6, true) {
            errors.push(format!("IPv6 policy {ipv6}: {error}"));
        }
        if let Err(error) = run_route_command(config, "-6", "del", &ipv6, true) {
            errors.push(format!("IPv6 {ipv6}: {error}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub(super) fn install_peer(config: &NodeConfig, peer: &PeerState) -> Result<(), String> {
    add_gateway_peer(config, &peer.public_key, &peer.ipv4, &peer.ipv6)?;
    if let Err(error) = sync_routes(config, peer) {
        let _ = remove_gateway_peer(config, &peer.public_key);
        let _ = remove_routes(config, peer);
        return Err(error);
    }
    Ok(())
}

pub(super) fn remove_peer(config: &NodeConfig, peer: &PeerState) -> Result<(), String> {
    let mut errors = Vec::new();
    if let Err(error) = remove_gateway_peer(config, &peer.public_key) {
        errors.push(format!("WireGuard peer {}: {error}", peer.public_key));
    }
    if let Err(error) = remove_routes(config, peer) {
        errors.push(format!("return routes: {error}"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub(super) fn set_gateway_up(config: &NodeConfig, up: bool) -> Result<(), String> {
    let output = kernel_output(
        Command::new(&config.ip_binary).args([
            "link",
            "set",
            "dev",
            &config.interface,
            if up { "up" } else { "down" },
        ]),
        config.command_deadline,
    )
    .map_err(|error| format!("cannot change node interface state: {error}"))?;
    if output.status.success() {
        // Some Linux WireGuard setups remove IPv6 addresses when an interface
        // is administratively brought down. Re-apply both configured gateway
        // addresses after quarantine so the next pmmandns bind and heartbeat
        // recovery see the same addresses as the node environment.
        if !up {
            ensure_wireguard_addresses(config)?;
        }
        Ok(())
    } else {
        Err("cannot change node interface state".into())
    }
}
