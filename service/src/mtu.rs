//! Windows path MTU discovery and the portable WireGuard size policy.
use super::*;

pub(super) const MIN_IPV6_TUNNEL_MTU: u16 = pmman_client_core::mtu::MIN_IPV6_TUNNEL_MTU;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MtuDecision {
    pub(super) mtu: u16,
}

/// Convert an underlay path MTU to the inner WireGuard MTU. The lower bound is
/// the IPv6 minimum MTU; a smaller value would make an IPv6 tunnel invalid,
/// so it is reported as an error instead of silently creating a broken one.
pub(super) fn tunnel_mtu_from_path(path_mtu: u16, outer_ipv6: bool) -> Result<u16, String> {
    pmman_client_core::mtu::tunnel_mtu_from_path(path_mtu, outer_ipv6).map_err(|error| {
        let overhead = if outer_ipv6 { 80 } else { 60 };
        match error.code.as_str() {
            "path_mtu_below_wireguard_overhead" => {
                format!("节点公网路径 MTU {path_mtu} 小于 WireGuard 外层开销 {overhead}")
            }
            "path_mtu_cannot_carry_ipv6" => format!(
                "节点公网路径 MTU {path_mtu} 不足以承载 IPv6 隧道（需要至少 {}）",
                MIN_IPV6_TUNNEL_MTU + overhead
            ),
            _ => error.to_string(),
        }
    })
}

#[cfg(windows)]
pub(super) fn ping_payload_succeeds(endpoint: std::net::SocketAddr, payload: u16) -> bool {
    let mut command = hidden_command("ping.exe");
    if endpoint.is_ipv6() {
        command.arg("-6");
    } else {
        // IPv4 DF is required for the response to represent the path MTU.
        command.arg("-f");
    }
    command_output_timeout(
        command
            .args(["-n", "1", "-w", "300", "-l"])
            .arg(payload.to_string())
            .arg(endpoint.ip().to_string()),
        std::time::Duration::from_secs(2),
    )
    .map(|output| output.status.success())
    .unwrap_or(false)
}

#[cfg(windows)]
pub(super) fn tracepath_style_probe(endpoint: std::net::SocketAddr) -> Option<u16> {
    // Windows does not ship Linux tracepath. `ping -f -l` is its closest
    // inbox equivalent for a path-MTU search: DF makes an oversized packet
    // fail at the first constraining hop, and binary search minimizes probes.
    // IPv6 ping does not expose a portable DF switch, so the same bounded
    // search is used and the ICMPv6 result is treated as advisory.
    probe_path_mtu(endpoint)
}

#[cfg(windows)]
pub(super) fn probe_path_mtu(endpoint: std::net::SocketAddr) -> Option<u16> {
    // The lower bound is deliberately above the smallest useful ICMP packet:
    // if it fails, ICMP is filtered or the path cannot carry a valid IPv6
    // tunnel, so use the interface-MTU fallback rather than trusting it.
    let (minimum_payload, maximum_payload, header) = if endpoint.is_ipv6() {
        (1200u16, 1452u16, 48u16)
    } else {
        (1200u16, 1472u16, 28u16)
    };
    if !ping_payload_succeeds(endpoint, minimum_payload) {
        return None;
    }
    let mut low = minimum_payload;
    let mut high = maximum_payload;
    while low < high {
        let candidate = low + (high - low).div_ceil(2);
        if ping_payload_succeeds(endpoint, candidate) {
            low = candidate;
        } else {
            high = candidate - 1;
        }
    }
    Some(low + header)
}

#[cfg(windows)]
pub(super) fn physical_interface_mtu(endpoint: std::net::SocketAddr) -> Option<u16> {
    let family = if endpoint.is_ipv6() { 6 } else { 4 };
    let address = endpoint.ip().to_string();
    let script = format!(
        "$route=Find-NetRoute -RemoteIPAddress '{address}' -ErrorAction SilentlyContinue | Where-Object {{$_.InterfaceIndex}} | Select-Object -First 1; if($route){{(Get-NetIPInterface -AddressFamily {family} -InterfaceIndex $route.InterfaceIndex -ErrorAction SilentlyContinue | Select-Object -First 1).NlMtu}}"
    );
    let output = crate::command_output_timeout(
        hidden_command("powershell.exe").args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ]),
        std::time::Duration::from_secs(5),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .find_map(|value| value.parse::<u16>().ok())
}

#[cfg(windows)]
pub(super) fn decide_tunnel_mtu(endpoint: std::net::SocketAddr) -> Result<MtuDecision, String> {
    let ipv6 = endpoint.is_ipv6();
    let (path_mtu, source) = if let Some(path_mtu) = tracepath_style_probe(endpoint) {
        (Some(path_mtu), "tracepath_style_df_probe".to_string())
    } else if let Some(path_mtu) = physical_interface_mtu(endpoint) {
        (Some(path_mtu), "physical_interface_mtu".to_string())
    } else {
        (None, "safe_fallback".to_string())
    };
    let mtu = match path_mtu {
        Some(path_mtu) => tunnel_mtu_from_path(path_mtu, ipv6)?,
        // A filtered ICMP endpoint must not prevent connection. 1280 is the
        // only valid IPv6 inner fallback and is recorded for diagnostics.
        None => MIN_IPV6_TUNNEL_MTU,
    };
    diagnostics::log(
        "mtu",
        &format!(
            "endpoint={} path_mtu={} source={} tunnel_mtu={}",
            endpoint,
            path_mtu
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".into()),
            source,
            mtu
        ),
    );
    Ok(MtuDecision { mtu })
}
