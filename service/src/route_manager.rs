//! Routes owned by a Pmman WireGuard tunnel.
//!
//! `AllowedIPs` is the WireGuard cryptokey selector.  It is deliberately
//! separate from this module because the client must be able to receive a
//! global IPv6 source while keeping the user's existing IPv6 default route.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RouteSpec {
    pub destination: IpAddr,
    pub prefix_len: u8,
    pub metric: u32,
}

impl RouteSpec {
    pub fn parse(value: &str, metric: u32) -> Result<Self, String> {
        let (address, prefix) = value
            .trim()
            .split_once('/')
            .ok_or_else(|| format!("路由缺少前缀长度：{value}"))?;
        let destination = address
            .parse::<IpAddr>()
            .map_err(|error| format!("路由地址无效 {value}：{error}"))?;
        let prefix_len = prefix
            .parse::<u8>()
            .map_err(|error| format!("路由前缀无效 {value}：{error}"))?;
        let maximum = if destination.is_ipv4() { 32 } else { 128 };
        if prefix_len > maximum {
            return Err(format!("路由前缀超出范围：{value}"));
        }
        Ok(Self {
            destination,
            prefix_len,
            metric,
        })
    }

    pub fn cidr(&self) -> String {
        format!("{}/{}", self.destination, self.prefix_len)
    }
}

/// Build the host routes for one connection. The route list is already
/// authorized and assembled by the master; this function only adds the
/// gateway host routes. Internal and split modes retain a high-metric IPv6
/// default as a fallback for traffic sourced from the client's assigned GUA;
/// an available physical default should win by its lower effective metric.
pub fn plan(
    assigned_routes: &[String],
    gateway_ipv4: Option<&str>,
    gateway_ipv6: Option<&str>,
    ipv6_mode: &str,
) -> Result<Vec<RouteSpec>, String> {
    let mode = pmman_client_core::routing::TrafficMode::parse(ipv6_mode)
        .map_err(|error| error.to_string())?;
    pmman_client_core::routing::plan_route_specs(assigned_routes, gateway_ipv4, gateway_ipv6, mode)
        .map(|routes| {
            routes
                .into_iter()
                .map(|route| RouteSpec::parse(&route.cidr, route.metric))
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| error.to_string())?
}

/// Windows identifies an adapter by LUID. Interface indices and aliases may
/// be reused as soon as the old WireGuard service exits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owner {
    Tunnel,
    Peer(uuid::Uuid),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Created {
    owner: Owner,
    luid: u64,
}

#[derive(Default)]
struct OwnedRoutes(HashMap<RouteSpec, Created>);

impl OwnedRoutes {
    /// The adapter returns None for an already present route. Never take
    /// ownership of it, or roll it back if a later insertion fails.
    fn install(
        &mut self,
        owner: Owner,
        routes: &[RouteSpec],
        deadline: Instant,
        mut add: impl FnMut(&RouteSpec) -> Result<Option<u64>, String>,
        mut remove: impl FnMut(u64, &RouteSpec) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut created = Vec::new();
        let result = (|| {
            for route in routes {
                if Instant::now() >= deadline {
                    return Err("Pmman 路由安装超时".to_owned());
                }
                if let Some(previous) = self.0.get(route) {
                    // A host route can also be part of the master route plan.
                    // Removing a temporary peer must never remove that route.
                    if previous.owner == owner || previous.owner == Owner::Tunnel {
                        continue;
                    }
                    return Err(format!("路由 {} 仍被其他互联设备占用", route.cidr()));
                }
                if let Some(luid) = add(route)
                    .map_err(|error| format!("Pmman 路由 {} 配置失败：{error}", route.cidr()))?
                {
                    self.0.insert(route.clone(), Created { owner, luid });
                    created.push(route);
                }
            }
            if Instant::now() >= deadline {
                return Err("Pmman 路由安装超时".to_owned());
            }
            Ok(())
        })();
        if let Err(error) = result {
            return match self.remove(Some(owner), created.into_iter().rev(), &mut remove) {
                Ok(()) => Err(error),
                Err(rollback) => Err(format!("{error}；回滚失败：{rollback}")),
            };
        }
        Ok(())
    }

    /// Always try the other address family. Keep *every* failed deletion in
    /// the ledger for the next reconciliation, with bounded diagnostic text.
    fn remove<'a>(
        &mut self,
        owner: Option<Owner>,
        routes: impl IntoIterator<Item = &'a RouteSpec>,
        mut remove: impl FnMut(u64, &RouteSpec) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut failed = 0;
        let mut first = None;
        for route in routes {
            let Some(&entry) = self.0.get(route) else {
                continue;
            };
            if owner.is_some_and(|owner| entry.owner != owner) {
                continue;
            }
            match remove(entry.luid, route) {
                Ok(()) => {
                    self.0.remove(route);
                }
                Err(error) => {
                    failed += 1;
                    first.get_or_insert_with(|| format!("{}：{error}", route.cidr()));
                }
            }
        }
        match first {
            Some(error) => Err(format!("{failed} 条路由清理失败，首项 {error}")),
            None => Ok(()),
        }
    }
}

pub struct RouteManager {
    tunnel: String,
    owned: Mutex<OwnedRoutes>,
}

/// Windows is the current composition root, but the route implementation also
/// satisfies the platform-independent port. This keeps the OS calls here and
/// lets a future Linux netlink adapter implement the same core contract.
impl pmman_client_core::platform::RoutePort for RouteManager {
    fn install(
        &self,
        routes: &[pmman_client_core::platform::RouteSpec],
        ctx: &pmman_client_core::platform::OperationContext<'_>,
    ) -> Result<(), pmman_client_core::CoreError> {
        ctx.check(pmman_client_core::Phase::Routes)?;
        let converted = routes
            .iter()
            .map(|route| RouteSpec::parse(&route.cidr, route.metric))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| {
                pmman_client_core::CoreError::new("route_invalid", pmman_client_core::Phase::Routes)
                    .source(error)
            })?;
        self.install_with_timeout(&converted, ctx.remaining())
            .map_err(|error| {
                pmman_client_core::CoreError::new(
                    "route_install_failed",
                    pmman_client_core::Phase::Routes,
                )
                .retryable()
                .source(error)
            })
    }

    fn clear_owned(
        &self,
        ctx: &pmman_client_core::platform::OperationContext<'_>,
    ) -> Result<(), pmman_client_core::CoreError> {
        ctx.check(pmman_client_core::Phase::Cleanup)?;
        self.clear().map_err(|error| {
            pmman_client_core::CoreError::new(
                "route_cleanup_failed",
                pmman_client_core::Phase::Cleanup,
            )
            .retryable()
            .source(error)
        })
    }

    fn owned(&self) -> Vec<pmman_client_core::platform::RouteSpec> {
        self.owned
            .lock()
            .map(|routes| {
                routes
                    .0
                    .keys()
                    .map(|route| pmman_client_core::platform::RouteSpec {
                        cidr: route.cidr(),
                        metric: route.metric,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl RouteManager {
    pub fn new(tunnel: impl Into<String>) -> Self {
        Self {
            tunnel: tunnel.into(),
            owned: Mutex::new(OwnedRoutes::default()),
        }
    }

    pub fn install_with_timeout(
        &self,
        routes: &[RouteSpec],
        timeout: Duration,
    ) -> Result<(), String> {
        self.install_owned(Owner::Tunnel, routes, timeout)
    }

    pub(super) fn install_peer(
        &self,
        id: uuid::Uuid,
        routes: &[RouteSpec; 2],
    ) -> Result<(), String> {
        // The tunnel is already established here. Bound transient interface
        // lookup/retry costs while the shared session mutation gate is held.
        self.install_owned(Owner::Peer(id), routes, Duration::from_secs(1))
    }

    fn install_owned(
        &self,
        owner: Owner,
        routes: &[RouteSpec],
        timeout: Duration,
    ) -> Result<(), String> {
        let start = Instant::now();
        let deadline = start + timeout;
        let mut owned = self.owned.lock().expect("route state poisoned");
        #[cfg(windows)]
        let mut add = {
            let mut luid = wait_for_interface(&self.tunnel, deadline)?;
            let mut committed = false;
            move |route: &RouteSpec| {
                let created = add_route(&self.tunnel, &mut luid, route, deadline, !committed)?;
                committed = true;
                Ok(created.then_some(luid))
            }
        };
        #[cfg(not(windows))]
        let mut add = |_: &RouteSpec| Ok(Some(1));
        let result = owned.install(owner, routes, deadline, &mut add, delete_route);
        if result.is_err() || owner == Owner::Tunnel {
            route_log(&format!(
                "route_install tunnel={} requested={} owned={} elapsed_ms={} result={:?}",
                self.tunnel,
                routes.len(),
                owned.0.len(),
                start.elapsed().as_millis(),
                result
            ));
        }
        result
    }

    pub(super) fn remove_peer(
        &self,
        id: uuid::Uuid,
        routes: &[RouteSpec; 2],
    ) -> Result<(), String> {
        self.owned.lock().expect("route state poisoned").remove(
            Some(Owner::Peer(id)),
            routes,
            delete_route,
        )
    }

    pub fn clear(&self) -> Result<(), String> {
        let start = Instant::now();
        let mut owned = self.owned.lock().expect("route state poisoned");
        let routes = owned.0.keys().cloned().collect::<Vec<_>>();
        // Disconnect normally removes the interface first. Once its absence
        // is confirmed, Windows has already discarded its ActiveStore rows.
        #[cfg(windows)]
        let mut absent = HashMap::new();
        let result = owned.remove(None, &routes, |luid, route| {
            #[cfg(windows)]
            if *absent.entry(luid).or_insert_with(|| interface_absent(luid)) {
                return Ok(());
            }
            delete_route(luid, route)
        });
        route_log(&format!(
            "route_clear tunnel={} requested={} remaining={} elapsed_ms={} result={:?}",
            self.tunnel,
            routes.len(),
            owned.0.len(),
            start.elapsed().as_millis(),
            result
        ));
        result
    }
}

#[cfg(windows)]
fn interface_absent(luid: u64) -> bool {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NOT_FOUND},
        NetworkManagement::{IpHelper::ConvertInterfaceLuidToIndex, Ndis::NET_LUID_LH},
    };
    let mut index = 0;
    let status = unsafe { ConvertInterfaceLuidToIndex(&NET_LUID_LH { Value: luid }, &mut index) };
    matches!(status, ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND)
}

#[cfg(windows)]
fn interface_luid(alias: &str, deadline: Instant) -> Result<u64, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::NetworkManagement::{
        IpHelper::{ConvertInterfaceAliasToLuid, ConvertInterfaceIndexToLuid},
        Ndis::NET_LUID_LH,
    };

    let wide = std::ffi::OsStr::new(alias)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut luid = NET_LUID_LH { Value: 0 };
    let mut status = unsafe { ConvertInterfaceAliasToLuid(wide.as_ptr(), &mut luid) };
    if status != 0 {
        // Some Windows builds return ERROR_INVALID_PARAMETER for a new alias
        // even though Get-NetAdapter can already resolve its index.
        if let Some(index) = powershell_interface_index(alias, deadline) {
            status = unsafe { ConvertInterfaceIndexToLuid(index, &mut luid) };
        }
    }
    if status != 0 {
        return Err(format!(
            "无法找到 WireGuard 接口 {alias}（Windows 错误 {status}）"
        ));
    }
    Ok(unsafe { luid.Value })
}

#[cfg(windows)]
fn wait_for_interface(alias: &str, deadline: Instant) -> Result<u64, String> {
    let deadline = deadline.min(Instant::now() + Duration::from_secs(20));
    let mut last_error = String::new();
    while Instant::now() < deadline {
        match interface_luid(alias, deadline) {
            Ok(luid) => return Ok(luid),
            Err(error) => last_error = error,
        }
        std::thread::sleep(
            Duration::from_millis(250).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    Err(format!(
        "无法找到 WireGuard 接口 {alias}（接口启动超时；{last_error}）"
    ))
}

#[cfg(windows)]
fn powershell_interface_index(alias: &str, deadline: Instant) -> Option<u32> {
    // tunnel names are validated by the caller to [A-Za-z0-9_-], so this
    // single-quoted PowerShell literal cannot be used for command injection.
    let timeout = deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_secs(4));
    if timeout.is_zero()
        || !alias
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    let script = format!(
        "$ErrorActionPreference='Stop';(Get-NetAdapter -Name '{alias}' -ErrorAction Stop).ifIndex"
    );
    let mut command = std::process::Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x08000000);
    let output = crate::command_output_timeout(&mut command, timeout).ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u32>()
        .ok()
}

#[cfg(windows)]
fn sockaddr(address: IpAddr) -> windows_sys::Win32::Networking::WinSock::SOCKADDR_INET {
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, IN6_ADDR, IN6_ADDR_0, IN_ADDR, IN_ADDR_0, SOCKADDR_IN, SOCKADDR_IN6,
        SOCKADDR_IN6_0, SOCKADDR_INET,
    };
    match address {
        IpAddr::V4(address) => SOCKADDR_INET {
            Ipv4: SOCKADDR_IN {
                sin_family: AF_INET,
                sin_port: 0,
                sin_addr: IN_ADDR {
                    S_un: IN_ADDR_0 {
                        S_addr: u32::from_ne_bytes(address.octets()),
                    },
                },
                sin_zero: [0; 8],
            },
        },
        IpAddr::V6(address) => SOCKADDR_INET {
            Ipv6: SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                sin6_port: 0,
                sin6_flowinfo: 0,
                sin6_addr: IN6_ADDR {
                    u: IN6_ADDR_0 {
                        Byte: address.octets(),
                    },
                },
                Anonymous: SOCKADDR_IN6_0 { sin6_scope_id: 0 },
            },
        },
    }
}

#[cfg(windows)]
fn empty_sockaddr(ipv6: bool) -> windows_sys::Win32::Networking::WinSock::SOCKADDR_INET {
    if ipv6 {
        sockaddr(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED))
    } else {
        sockaddr(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))
    }
}

#[cfg(windows)]
fn make_row(
    luid: u64,
    route: &RouteSpec,
) -> windows_sys::Win32::NetworkManagement::IpHelper::MIB_IPFORWARD_ROW2 {
    use std::mem::MaybeUninit;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        InitializeIpForwardEntry, IP_ADDRESS_PREFIX, MIB_IPFORWARD_ROW2,
    };
    use windows_sys::Win32::Networking::WinSock::{NlroManual, MIB_IPPROTO_NETMGMT};

    let mut row = MaybeUninit::<MIB_IPFORWARD_ROW2>::uninit();
    unsafe { InitializeIpForwardEntry(row.as_mut_ptr()) };
    let mut row = unsafe { row.assume_init() };
    row.InterfaceLuid.Value = luid;
    row.InterfaceIndex = 0;
    row.DestinationPrefix = IP_ADDRESS_PREFIX {
        Prefix: sockaddr(route.destination),
        PrefixLength: route.prefix_len,
    };
    row.NextHop = empty_sockaddr(route.destination.is_ipv6());
    // This is the site prefix, not the destination prefix. Zero means the
    // route is not tied to a site-prefix policy (the normal host-route case).
    row.SitePrefixLength = 0;
    row.ValidLifetime = u32::MAX;
    row.PreferredLifetime = u32::MAX;
    row.Metric = route.metric;
    row.Protocol = MIB_IPPROTO_NETMGMT;
    row.Loopback = 0;
    row.AutoconfigureAddress = 0;
    row.Publish = 0;
    row.Immortal = 1;
    row.Origin = NlroManual;
    row
}

#[cfg(windows)]
fn add_route(
    alias: &str,
    luid: &mut u64,
    route: &RouteSpec,
    deadline: Instant,
    may_refresh: bool,
) -> Result<bool, String> {
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND, ERROR_OBJECT_ALREADY_EXISTS,
    };
    use windows_sys::Win32::NetworkManagement::IpHelper::CreateIpForwardEntry2;

    let deadline = deadline.min(Instant::now() + Duration::from_secs(12));
    loop {
        let row = make_row(*luid, route);
        let status = unsafe { CreateIpForwardEntry2(&row) };
        match status {
            0 => return Ok(true),
            ERROR_OBJECT_ALREADY_EXISTS => return Ok(false),
            ERROR_NOT_FOUND | ERROR_INVALID_PARAMETER => {}
            _ => return Err(format!("Windows 错误 {status}")),
        }
        // A freshly created adapter may be visible before routing is ready.
        // Resolve a replacement only before the first successful insertion:
        // splitting a batch across two adapters is never a working result.
        std::thread::sleep(
            Duration::from_millis(250).min(deadline.saturating_duration_since(Instant::now())),
        );
        if Instant::now() < deadline {
            if let Ok(current) = interface_luid(alias, deadline) {
                if !may_refresh && *luid != current {
                    return Err("配置路由时 WireGuard 接口已更换".into());
                }
                *luid = current;
            }
        }
        if Instant::now() >= deadline {
            return Err(format!("Windows 错误 {status}（WireGuard 接口尚未就绪）"));
        }
    }
}

fn route_log(message: &str) {
    crate::diagnostics::log("route", message);
}

#[cfg(windows)]
fn delete_route(luid: u64, route: &RouteSpec) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NOT_FOUND},
        NetworkManagement::IpHelper::{DeleteIpForwardEntry2, GetIpForwardEntry2},
    };

    // DeleteIpForwardEntry2 does not use Metric as part of its key. A
    // replacement row with a changed metric or protocol belongs to its writer.
    let row = make_row(luid, route);
    let mut current = row;
    let status = unsafe { GetIpForwardEntry2(&mut current) };
    match status {
        ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND => return Ok(()),
        0 if current.Metric != row.Metric || current.Protocol != row.Protocol => return Ok(()),
        0 => {}
        _ => return Err(format!("读取路由失败，Windows 错误 {status}")),
    }
    let status = unsafe { DeleteIpForwardEntry2(&row) };
    if matches!(status, 0 | ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(format!("Windows 错误 {status}"))
    }
}

#[cfg(not(windows))]
fn delete_route(_: u64, _: &RouteSpec) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests;
