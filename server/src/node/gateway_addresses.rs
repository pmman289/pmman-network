//! Retire only addresses owned by a previous gateway snapshot. A process
//! restart loses its live config, but not the master's list of pending hosts.
use super::*;
use crate::gateway_transition::MAX_RETIRING_GATEWAYS;
use std::net::IpAddr;

#[derive(Deserialize, PartialEq, Eq)]
struct Address {
    local: IpAddr,
    prefixlen: u8,
}

impl Address {
    fn same_ipv4_subnet(&self, other: &Self) -> bool {
        let (IpAddr::V4(left), IpAddr::V4(right)) = (self.local, other.local) else {
            return false;
        };
        // inventory() already validated both prefix lengths. Be conservative
        // when the kernel may drop a secondary with the primary address.
        self.prefixlen == other.prefixlen
            && (u32::from(left) ^ u32::from(right)).leading_zeros() >= u32::from(self.prefixlen)
    }

    fn parse(value: &str, v6: bool) -> Result<Self, String> {
        checked_address(value, v6)?;
        let local = host_address(value).ok_or("invalid WireGuard address")?;
        let prefixlen = match value.split_once('/') {
            Some((_, prefix)) => prefix.parse().map_err(|_| "invalid WireGuard prefix")?,
            None if v6 => 128,
            None => 32,
        };
        Ok(Self { local, prefixlen })
    }

    fn change(&self, config: &NodeConfig, operation: &str) -> Result<(), String> {
        change_address(
            config,
            if self.local.is_ipv6() { "-6" } else { "-4" },
            operation,
            &format!("{}/{}", self.local, self.prefixlen),
        )
    }
}

fn inventory(config: &NodeConfig) -> Result<Vec<Address>, String> {
    #[derive(Deserialize)]
    struct Interface {
        ifname: String,
        addr_info: Vec<Address>,
    }
    let output = kernel_output(
        Command::new(&config.ip_binary).args(["-j", "address", "show", "dev", &config.interface]),
        config.command_deadline,
    )?;
    if !output.status.success() {
        return Err("cannot inspect WireGuard addresses".into());
    }
    let [link]: [Interface; 1] =
        serde_json::from_slice(&output.stdout).map_err(|_| "invalid WireGuard inventory")?;
    if link.ifname != config.interface
        || link
            .addr_info
            .iter()
            .any(|a| a.prefixlen > if a.local.is_ipv6() { 128 } else { 32 })
    {
        return Err("unexpected WireGuard address inventory".into());
    }
    Ok(link.addr_info)
}

pub(crate) fn apply_master_gateway_addresses(
    config: &mut NodeConfig,
    network: &NodeNetworkConfig,
    transition: Option<&GatewayTransition>,
) -> Result<(), String> {
    // Older masters omit unconfigured families. Only a specific retirement
    // authorizes removing one without a replacement.
    let mut retiring = transition.map_or_else(Vec::new, |t| t.retiring.clone());
    if transition.is_some_and(|t| t.id.is_nil() || t.retiring.is_empty())
        || retiring.len() > MAX_RETIRING_GATEWAYS
        || retiring
            .iter()
            .any(|ip| ip.is_unspecified() || ip.is_multicast())
    {
        return Err("invalid gateway transition".into());
    }
    let target = |old: &Option<String>, next: &Option<String>| {
        next.clone().or_else(|| {
            old.clone()
                .filter(|s| !host_address(s).is_some_and(|ip| retiring.contains(&ip)))
        })
    };
    let ipv4 = target(&config.ipv4_address, &network.gateway_ipv4);
    let ipv6 = target(&config.ipv6_address, &network.gateway_ipv6);
    if transition.is_none()
        && config.bootstrap_addresses.is_empty()
        && config.ipv4_address == ipv4
        && config.ipv6_address == ipv6
    {
        return Ok(());
    }
    // Check the complete change before touching the interface.
    let mut desired = Vec::new();
    for (value, v6) in [(&ipv4, false), (&ipv6, true)] {
        if let Some(value) = value {
            let address = Address::parse(value, v6)?;
            if retiring.contains(&address.local) {
                return Err("gateway target cannot also be retired".into());
            }
            desired.push(address);
        }
    }
    for previous in [&config.ipv4_address, &config.ipv6_address]
        .into_iter()
        .flatten()
    {
        if let Some(ip) = host_address(previous) {
            if !desired.iter().any(|address| address.local == ip) {
                retiring.push(ip);
            }
        }
    }
    let stale = |address: &Address| {
        retiring.contains(&address.local)
            || (config.bootstrap_addresses.contains(&address.local)
                && desired.iter().any(|next| {
                    next.local.is_ipv4() == address.local.is_ipv4() && next.local != address.local
                }))
            || desired
                .iter()
                .any(|next| next.local == address.local && next != address)
    };
    // Linux may keep two prefix lengths for the same IPv4 host. Remove the
    // exact observed CIDR, and restore desired addresses after any primary
    // deletion (which can remove secondaries). Never flush the interface.
    let installed = inventory(config)?;
    for previous in installed.iter().filter(|address| stale(address)) {
        if installed.iter().any(|other| {
            !stale(other) && !desired.contains(other) && previous.same_ipv4_subnet(other)
        }) {
            return Err(
                "another address shares the retiring IPv4 subnet; refusing to remove it".into(),
            );
        }
    }
    for address in installed.iter().filter(|a| stale(a)) {
        address.change(config, "del")?;
    }
    for address in &desired {
        address.change(config, "replace")?;
    }
    // A command's exit status alone is insufficient. On failure the caller
    // quarantines the link, withholds the ACK and retries the same snapshot.
    let actual = inventory(config)?;
    if actual.iter().any(stale) || !desired.iter().all(|target| actual.contains(target)) {
        return Err("WireGuard gateway addresses did not converge".into());
    }
    config.ipv4_address = ipv4;
    config.ipv6_address = ipv6;
    config.bootstrap_addresses.clear();
    Ok(())
}
