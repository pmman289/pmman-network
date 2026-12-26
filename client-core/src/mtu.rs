use crate::errors::{CoreError, Phase};

pub const MIN_IPV6_TUNNEL_MTU: u16 = 1280;
pub const MAX_TUNNEL_MTU: u16 = 1420;

/// Convert an underlay path MTU into an inner WireGuard MTU.
pub fn tunnel_mtu_from_path(path_mtu: u16, outer_ipv6: bool) -> Result<u16, CoreError> {
    let overhead = if outer_ipv6 { 80 } else { 60 };
    let inner = path_mtu
        .checked_sub(overhead)
        .ok_or_else(|| CoreError::new("path_mtu_below_wireguard_overhead", Phase::Probe))?;
    if inner < MIN_IPV6_TUNNEL_MTU {
        return Err(
            CoreError::new("path_mtu_cannot_carry_ipv6", Phase::Probe).action("path_mtu_required")
        );
    }
    Ok(inner.min(MAX_TUNNEL_MTU))
}

pub fn fallback_tunnel_mtu() -> u16 {
    MIN_IPV6_TUNNEL_MTU
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_and_ipv6_outer_overhead_are_applied() {
        assert_eq!(tunnel_mtu_from_path(1500, false).unwrap(), 1420);
        assert_eq!(tunnel_mtu_from_path(1500, true).unwrap(), 1420);
        assert_eq!(tunnel_mtu_from_path(1360, true).unwrap(), 1280);
    }

    #[test]
    fn invalid_path_is_rejected_instead_of_claiming_ipv6_support() {
        assert_eq!(
            tunnel_mtu_from_path(1359, true).unwrap_err().code,
            "path_mtu_cannot_carry_ipv6"
        );
        assert_eq!(fallback_tunnel_mtu(), 1280);
    }
}
