//! Bounded DNS forwarding shared by the node and Windows session resolver.
use serde::{Deserialize, Serialize};
pub type CompiledGroups = (Vec<SocketAddr>, Vec<(String, Vec<SocketAddr>)>);
use std::{
    collections::{HashMap, HashSet},
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, RwLock,
    },
    thread,
    time::{Duration, Instant},
};

// Keep resolver failure bounded. A node may have an IPv6 upstream configured
// even when the current client network only has IPv4 (or vice versa). Waiting
// several seconds for each selected group makes a normal fallback lookup feel
// like the DNS service is frozen. Queries within a group are already issued
// concurrently, so a short per-upstream budget is enough to preserve a fast
// healthy path while still allowing the next group to answer.
const RESOLUTION_DEADLINE: Duration = Duration::from_secs(2);
const UPSTREAM_TIMEOUT: Duration = Duration::from_millis(450);
const NEGATIVE_GRACE: Duration = Duration::from_millis(60);

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RouteRule {
    pub suffix: String,
    pub upstreams: Vec<String>,
}

#[derive(Clone, Default)]
pub struct Policy {
    pub primary: Vec<SocketAddr>,
    pub fallback: Vec<SocketAddr>,
    /// The domestic group performs mrouter-compatible A/AAAA joint lookup.
    /// An empty group keeps the generic forwarding behavior for callers that
    /// do not use domestic/foreign classification (for example the client
    /// side local fallback listener).
    pub domestic_upstreams: Vec<SocketAddr>,
    pub rules: Vec<(String, Vec<SocketAddr>)>,
    /// Rules compiled from the node's geosite.dat. These are evaluated after
    /// explicit administrator rules and before the default upstreams.
    pub geosite: Option<Arc<crate::geosite::Router>>,
    /// None is appropriate only for loopback-only client listeners.
    pub allowed_sources: Option<HashSet<IpAddr>>,
}

fn query_name(packet: &[u8]) -> Option<String> {
    if packet.len() < 13 {
        return None;
    }
    let mut offset = 12;
    let mut labels = Vec::new();
    loop {
        let length = *packet.get(offset)? as usize;
        offset += 1;
        if length == 0 {
            break;
        }
        if length > 63 || offset.checked_add(length)? > packet.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&packet[offset..offset + length]).to_ascii_lowercase());
        offset += length;
    }
    (!labels.is_empty()).then(|| labels.join("."))
}

pub fn endpoint(value: &str) -> Result<SocketAddr, String> {
    let address = value
        .trim()
        .parse::<SocketAddr>()
        .or_else(|_| {
            value
                .trim()
                .parse::<IpAddr>()
                .map(|ip| SocketAddr::new(ip, 53))
        })
        .map_err(|_| "DNS 地址必须是 IP、IP:端口或 [IPv6]:端口".to_string())?;
    if address.port() == 0 || address.ip().is_unspecified() || address.ip().is_multicast() {
        return Err("DNS 地址或端口无效".into());
    }
    Ok(address)
}

pub fn normalize_suffix(value: &str) -> Result<String, String> {
    let suffix = value
        .trim()
        .strip_prefix("domain:")
        .or_else(|| value.trim().strip_prefix("DOMAIN:"))
        .unwrap_or(value.trim())
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if suffix.is_empty()
        || suffix.len() > 253
        || suffix.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err(format!("DNS 域名后缀无效：{value}"));
    }
    Ok(suffix)
}

/// The embedded node resolver supports exactly two upstream groups. Compile
/// this policy on both sides of the heartbeat before accepting a change.
#[derive(Debug)]
pub struct NodePolicy {
    pub listen: Vec<SocketAddr>,
    pub domestic_upstreams: Vec<String>,
    pub foreign_upstreams: Vec<String>,
    pub domestic_rules: Vec<String>,
    pub foreign_rules: Vec<String>,
    pub default_group: &'static str,
}

fn group_endpoints(values: &[String]) -> Result<Vec<SocketAddr>, String> {
    if values.len() > 4 {
        return Err("每组 DNS 上游最多 4 个地址".into());
    }
    let mut endpoints = values
        .iter()
        .map(|value| {
            let addr = endpoint(value)?;
            // Go's netip.Unmap treats IPv4-mapped IPv6 as IPv4.
            let ip = addr.ip().to_canonical();
            if ip.is_unspecified() || ip.is_multicast() {
                return Err("DNS 上游地址无效".into());
            }
            Ok(SocketAddr::new(ip, addr.port()))
        })
        .collect::<Result<Vec<_>, String>>()?;
    // Ordering and the spelling of :53 are irrelevant. Keep multiplicity so
    // [a, a] cannot masquerade as the complete group [a, b].
    endpoints.sort_unstable();
    Ok(endpoints)
}

#[derive(Clone, Copy)]
enum RuleGroup {
    Domestic,
    Foreign,
}

struct NodeGroups<'a> {
    domestic: &'a [String],
    foreign: &'a [String],
    rules: Vec<RuleGroup>,
}

fn node_groups(network: &crate::NodeNetworkConfig) -> Result<NodeGroups<'_>, String> {
    let fallback = &network.pmmandns_upstreams;
    let domestic = if network.pmmandns_domestic_upstreams.is_empty() {
        fallback
    } else {
        &network.pmmandns_domestic_upstreams
    };
    let foreign = if network.pmmandns_foreign_upstreams.is_empty() {
        fallback
    } else {
        &network.pmmandns_foreign_upstreams
    };
    let domestic_addresses = group_endpoints(domestic)?;
    let foreign_addresses = group_endpoints(foreign)?;
    let mut rules = Vec::with_capacity(network.pmmandns_rules.len());
    for rule in &network.pmmandns_rules {
        let upstreams = group_endpoints(&rule.upstreams)?;
        let matches_domestic = !upstreams.is_empty() && upstreams == domestic_addresses;
        let matches_foreign = !upstreams.is_empty() && upstreams == foreign_addresses;
        // Identical endpoints can still have different A/AAAA behavior. Keep
        // the old node's literal match when the spelling distinguishes them.
        let literal = |group: &[String]| rule.upstreams.iter().all(|ip| group.contains(ip));
        rules.push(match (matches_domestic, matches_foreign) {
            (true, true) if literal(foreign) && !literal(domestic) => RuleGroup::Foreign,
            (true, _) => RuleGroup::Domestic,
            (_, true) => RuleGroup::Foreign,
            _ => {
                return Err(format!(
                    "pmmandns 规则 {} 的上游必须与国内或国外 DNS 组的全部地址和端口一致",
                    rule.suffix
                ))
            }
        });
    }
    Ok(NodeGroups {
        domestic,
        foreign,
        rules,
    })
}

/// Older nodes compare literal upstream strings. Preserve their grouping
/// even when the input rule used an equivalent IP spelling or omitted :53.
pub fn align_node_rule_upstreams(network: &mut crate::NodeNetworkConfig) -> Result<(), String> {
    if network.pmmandns_rules.is_empty() {
        return Ok(());
    }
    let groups = node_groups(network)?;
    let domestic = groups.domestic.to_vec();
    let foreign = groups.foreign.to_vec();
    let rules = groups.rules;
    for (rule, group) in network.pmmandns_rules.iter_mut().zip(rules) {
        rule.upstreams.clone_from(match group {
            RuleGroup::Domestic => &domestic,
            RuleGroup::Foreign => &foreign,
        });
    }
    Ok(())
}

/// Call after applying the master's managed defaults. An empty listen list
/// means all configured gateways. Explicit external resolvers stay external.
pub fn node_policy(network: &crate::NodeNetworkConfig) -> Result<Option<NodePolicy>, String> {
    network.validate_managed_dns()?;
    let mut listen = Vec::new();
    let mut listeners = HashSet::new();
    for value in &network.dns_servers {
        let ip = value.parse::<IpAddr>().map_err(|_| "节点 DNS 地址无效")?;
        let addr = SocketAddr::new(ip, 53);
        if listeners.insert(addr) {
            listen.push(addr);
        }
    }
    if !network.managed_dns_enabled() {
        return Ok(None);
    }
    let gateways = [
        network.gateway_ipv4.as_deref(),
        network.gateway_ipv6.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|cidr| cidr.split('/').next()?.parse::<IpAddr>().ok())
    .collect::<Vec<_>>();
    if gateways.is_empty() || listen.iter().any(|addr| !gateways.contains(&addr.ip())) {
        return Err("pmmandns 监听地址必须是节点 WireGuard 网关地址".into());
    }
    if listen.is_empty() {
        listen.extend(gateways.iter().map(|ip| SocketAddr::new(*ip, 53)));
    }
    for group in [
        &network.pmmandns_upstreams,
        &network.pmmandns_domestic_upstreams,
        &network.pmmandns_foreign_upstreams,
    ] {
        for upstream in group_endpoints(group)? {
            if gateways.iter().any(|ip| ip.to_canonical() == upstream.ip()) {
                return Err("pmmandns 上游不能指向本节点的网关地址，即使端口不同".into());
            }
        }
    }
    if network.pmmandns_geosite_enabled
        && (network.pmmandns_domestic_upstreams.is_empty()
            || network.pmmandns_foreign_upstreams.is_empty())
    {
        return Err("启用 geosite 必须配置国内和国外两组上游 DNS".into());
    }
    if network.pmmandns_domestic_rules.len() + network.pmmandns_foreign_rules.len() > 50_000 {
        return Err("pmmandns 国内外域名规则最多 50000 条".into());
    }
    let default_group = match network
        .pmmandns_default_group
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "" | "foreign" => "foreign",
        "domestic" => "domestic",
        other => return Err(format!("pmmandns 默认分组无效：{other}")),
    };
    let groups = node_groups(network)?;
    let mut seen = HashSet::new();
    let mut add = |rules: &mut Vec<String>, value: &str| -> Result<(), String> {
        let suffix = normalize_suffix(value)?;
        if !seen.insert(suffix.clone()) {
            return Err(format!("pmmandns 分流规则重复：{suffix}"));
        }
        rules.push(suffix);
        Ok(())
    };
    let mut domestic_rules = Vec::new();
    let mut foreign_rules = Vec::new();
    for (lines, rules) in [
        (&network.pmmandns_domestic_rules, &mut domestic_rules),
        (&network.pmmandns_foreign_rules, &mut foreign_rules),
    ] {
        for line in lines {
            if !line.trim().is_empty() && !line.trim().starts_with('#') {
                add(rules, line)?;
            }
        }
    }
    for (rule, group) in network.pmmandns_rules.iter().zip(groups.rules) {
        let rules = match group {
            RuleGroup::Domestic => &mut domestic_rules,
            RuleGroup::Foreign => &mut foreign_rules,
        };
        add(rules, &rule.suffix)?;
    }
    Ok(Some(NodePolicy {
        listen,
        domestic_upstreams: groups.domestic.to_vec(),
        foreign_upstreams: groups.foreign.to_vec(),
        domestic_rules,
        foreign_rules,
        default_group,
    }))
}

/// Compile the mrouter-compatible resolver groups into the runtime policy.
/// `pmmandns_upstreams` remains the legacy default and takes precedence when
/// present, so existing node configurations keep their behavior.
pub fn compile_groups(
    legacy_upstreams: &[String],
    domestic_upstreams: &[String],
    foreign_upstreams: &[String],
    domestic_rules: &[String],
    foreign_rules: &[String],
    default_group: &str,
    explicit_rules: &[RouteRule],
) -> Result<CompiledGroups, String> {
    let parse_group = |name: &str, values: &[String]| {
        values
            .iter()
            .map(|value| endpoint(value).map_err(|_| format!("{name} DNS 地址无效：{value}")))
            .collect::<Result<Vec<_>, _>>()
    };
    let domestic = parse_group("国内", domestic_upstreams)?;
    let foreign = parse_group("国外", foreign_upstreams)?;
    let primary = if !legacy_upstreams.is_empty() {
        parse_group("默认", legacy_upstreams)?
    } else {
        match default_group.trim().to_ascii_lowercase().as_str() {
            "" | "foreign" => foreign.clone(),
            "domestic" => domestic.clone(),
            other => return Err(format!("pmmandns 默认分组无效：{other}")),
        }
    };
    let mut rules = Vec::new();
    let mut seen = HashSet::new();
    let mut add_group =
        |group: &str, lines: &[String], upstreams: &[SocketAddr]| -> Result<(), String> {
            if lines
                .iter()
                .any(|line| !line.trim().is_empty() && !line.trim().starts_with('#'))
                && upstreams.is_empty()
            {
                return Err(format!("pmmandns {group} 分组存在域名规则但没有上游 DNS"));
            }
            for line in lines {
                if line.trim().is_empty() || line.trim().starts_with('#') {
                    continue;
                }
                let suffix = normalize_suffix(line)?;
                if !seen.insert(suffix.clone()) {
                    return Err(format!("pmmandns 分流规则重复：{suffix}"));
                }
                rules.push((suffix, upstreams.to_vec()));
            }
            Ok(())
        };
    add_group("国内", domestic_rules, &domestic)?;
    add_group("国外", foreign_rules, &foreign)?;
    for rule in explicit_rules {
        let suffix = normalize_suffix(&rule.suffix)?;
        let upstreams = rule
            .upstreams
            .iter()
            .map(|value| endpoint(value))
            .collect::<Result<Vec<_>, _>>()?;
        if upstreams.is_empty() {
            return Err(format!("DNS 分流规则 {suffix} 未配置上游 DNS"));
        }
        if !seen.insert(suffix.clone()) {
            return Err(format!("pmmandns 分流规则重复：{suffix}"));
        }
        rules.push((suffix, upstreams));
    }
    Ok((primary, rules))
}

fn question_end(packet: &[u8]) -> Option<usize> {
    if packet.len() < 12 || packet[4..6] != [0, 1] {
        return None;
    }
    let mut offset = 12;
    loop {
        let length = *packet.get(offset)? as usize;
        offset += 1;
        // Ordinary DNS queries have an uncompressed question. Reject pointers
        // rather than trusting loops or pointers into unvalidated data.
        if length > 63 {
            return None;
        }
        if length == 0 {
            break;
        }
        offset = offset.checked_add(length)?;
        if offset > packet.len() || offset > 267 {
            return None;
        }
    }
    (offset + 4 <= packet.len()).then_some(offset + 4)
}

fn matches_query(query: &[u8], response: &[u8]) -> bool {
    let Some(end) = question_end(query) else {
        return false;
    };
    response.len() >= end
        && query[..2] == response[..2]
        && response[2] & 0x80 != 0
        && query[2] & 0x78 == response[2] & 0x78
        && response[4..6] == [0, 1]
        && query[12..end].eq_ignore_ascii_case(&response[12..end])
}

fn has_answer(response: &[u8]) -> bool {
    response.len() >= 12
        && response[3] & 15 == 0
        && u16::from_be_bytes([response[6], response[7]]) > 0
}

pub fn failure(query: &[u8]) -> Vec<u8> {
    let end = question_end(query).unwrap_or(12).min(query.len());
    let mut response = query[..end].to_vec();
    response.resize(response.len().max(12), 0);
    response[2] = 0x80 | (response[2] & 0x79);
    response[3] = 0x82; // recursion available, SERVFAIL
    response[6..12].fill(0);
    if end == 12 {
        response[4..6].fill(0);
    }
    response
}

fn tcp_query(query: &[u8], upstream: SocketAddr, timeout: Duration) -> io::Result<Vec<u8>> {
    let mut stream = TcpStream::connect_timeout(&upstream, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&(query.len() as u16).to_be_bytes())?;
    stream.write_all(query)?;
    let mut header = [0; 2];
    stream.read_exact(&mut header)?;
    let mut response = vec![0; u16::from_be_bytes(header) as usize];
    stream.read_exact(&mut response)?;
    Ok(response)
}

fn skip_name(packet: &[u8], mut offset: usize) -> Option<usize> {
    loop {
        let length = *packet.get(offset)?;
        if length == 0 {
            return Some(offset + 1);
        }
        if length & 0xc0 == 0xc0 {
            return (offset + 2 <= packet.len()).then_some(offset + 2);
        }
        if length > 63 {
            return None;
        }
        offset = offset.checked_add(1 + length as usize)?;
        if offset > packet.len() {
            return None;
        }
    }
}

/// Record TTL positions as well as the expiry of the whole answer. DNS OPT
/// stores EDNS flags in the same slot, and signed messages cannot be rewritten.
fn cache_lifetime(response: &[u8]) -> Option<(Duration, Vec<usize>)> {
    let mut offset = question_end(response)?;
    if response.len() > 4096 || (response[2] & 0x82) != 0x80 || !matches!(response[3] & 15, 0 | 3) {
        return None;
    }
    let count = |at| usize::from(u16::from_be_bytes([response[at], response[at + 1]]));
    let answers = count(6);
    let mut minimum = 300u32;
    let mut positions = Vec::new();
    for _ in 0..answers + count(8) + count(10) {
        let head = skip_name(response, offset)?;
        let (kind, end) = resource_end(response, offset)?;
        offset = end;
        if kind == 41 {
            continue;
        }
        if matches!(kind, 24 | 250) {
            return None;
        }
        let at = head + 4;
        let ttl = u32::from_be_bytes(response.get(at..at + 4)?.try_into().ok()?);
        minimum = minimum.min(ttl);
        positions.push(at);
        if kind == 6 && (answers == 0 || response[3] & 15 == 3) {
            if end < head + 30 {
                return None;
            }
            let soa_minimum = u32::from_be_bytes(response.get(end - 4..end)?.try_into().ok()?);
            minimum = minimum.min(soa_minimum);
        }
    }
    if minimum == 0 || positions.is_empty() || offset != response.len() {
        return None;
    }
    Some((Duration::from_secs(u64::from(minimum)), positions))
}

fn query_upstream(query: &[u8], upstream: SocketAddr, deadline: Instant) -> Option<Vec<u8>> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let timeout = remaining.min(UPSTREAM_TIMEOUT);
    let bind = if upstream.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(upstream).ok()?;
    let mut request = query.to_vec();
    let id: u16 = rand::random();
    request[..2].copy_from_slice(&id.to_be_bytes());
    socket.set_read_timeout(Some(timeout)).ok()?;
    socket.send(&request).ok()?;
    let mut buffer = [0; 65535];
    let length = socket.recv(&mut buffer).ok()?;
    let mut response = buffer[..length].to_vec();
    if !matches_query(&request, &response) {
        return None;
    }
    if response[2] & 2 != 0 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        response = tcp_query(&request, upstream, remaining.min(timeout)).ok()?;
        if !matches_query(&request, &response) || response[2] & 2 != 0 {
            return None;
        }
    }
    response[..2].copy_from_slice(&query[..2]);
    Some(response)
}

/// Query one resolver group concurrently. A dead IPv6 resolver must not block
/// a healthy IPv4 resolver for every request, while fallback resolvers remain
/// isolated from a successful primary answer.
fn query_group(query: &[u8], servers: &[SocketAddr], deadline: Instant) -> Option<Vec<u8>> {
    let servers = servers
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    if servers.is_empty() {
        return None;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    for server in servers.iter().copied() {
        let sender = sender.clone();
        let query = query.to_vec();
        thread::spawn(move || {
            let _ = sender.send(query_upstream(&query, server, deadline));
        });
    }
    drop(sender);
    let mut negative = None;
    let mut negative_deadline: Option<Instant> = None;
    for _ in 0..servers.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        // Once one resolver has returned a genuine negative answer, give
        // sibling resolvers a short grace period for a positive split-DNS
        // answer, but do not wait the full dead-upstream timeout forever.
        let wait = if let Some(grace_deadline) = negative_deadline {
            remaining.min(grace_deadline.saturating_duration_since(Instant::now()))
        } else {
            remaining
        };
        if wait.is_zero() {
            break;
        }
        let Ok(Some(response)) = receiver.recv_timeout(wait) else {
            continue;
        };
        if has_answer(&response) {
            return Some(response);
        }
        if matches!(response[3] & 15, 0 | 3) {
            negative = Some(response);
            negative_deadline.get_or_insert_with(|| Instant::now() + NEGATIVE_GRACE);
        }
    }
    negative
}

struct CacheEntry {
    response: Vec<u8>,
    expires: Instant,
    ttl_offsets: Vec<usize>,
}

impl CacheEntry {
    fn answer(&self, now: Instant, query: &[u8]) -> Option<Vec<u8>> {
        let remaining = self.expires.checked_duration_since(now)?;
        if remaining.is_zero() || query.len() < 2 {
            return None;
        }
        let mut result = self.response.clone();
        result[..2].copy_from_slice(&query[..2]);
        let seconds = remaining.as_secs() as u32 + u32::from(remaining.subsec_nanos() > 0);
        for offset in &self.ttl_offsets {
            result[*offset..*offset + 4].copy_from_slice(&seconds.to_be_bytes());
        }
        Some(result)
    }
}

#[derive(Default)]
struct ResolverCache {
    entries: std::sync::Mutex<HashMap<Vec<u8>, CacheEntry>>,
}

fn cache_key(query: &[u8]) -> Vec<u8> {
    let mut key = query.to_vec();
    if key.len() >= 2 {
        key[..2].fill(0);
    }
    key
}

fn resolve_cached(query: &[u8], policy: &Policy, cache: &ResolverCache) -> Vec<u8> {
    let key = cache_key(query);
    if let Some(response) = cache
        .entries
        .lock()
        .unwrap()
        .get(&key)
        .and_then(|entry| entry.answer(Instant::now(), query))
    {
        return response;
    }
    let response = resolve_with_rules(query, policy, true);
    if let Some((ttl, ttl_offsets)) = cache_lifetime(&response) {
        let mut stored = response.clone();
        stored[..2].fill(0);
        let now = Instant::now();
        let mut entries = cache.entries.lock().unwrap();
        if entries.len() >= 2048 {
            entries.retain(|_, entry| entry.expires > now);
            if entries.len() >= 2048 {
                if let Some(oldest) = entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.expires)
                    .map(|(key, _)| key.clone())
                {
                    entries.remove(&oldest);
                }
            }
        }
        entries.insert(
            key,
            CacheEntry {
                response: stored,
                expires: now + ttl,
                ttl_offsets,
            },
        );
    }
    response
}

pub fn resolve(query: &[u8], policy: &Policy) -> Vec<u8> {
    resolve_with_rules(query, policy, false)
}

fn explicit_servers<'a>(
    policy: &'a Policy,
    name: &str,
    sorted: bool,
) -> Option<&'a Vec<SocketAddr>> {
    if sorted {
        // Listeners order rules only once. Walk complete labels from longest
        // to shortest, without allocating a dotted suffix for every rule.
        let mut candidate = name;
        loop {
            if let Ok(position) = policy
                .rules
                .binary_search_by(|(s, _)| s.as_str().cmp(candidate))
            {
                return Some(&policy.rules[position].1);
            }
            candidate = candidate.split_once('.')?.1;
        }
    }
    // The standalone public resolver also accepts an unsorted policy.
    policy
        .rules
        .iter()
        .filter(|(suffix, _)| {
            name.strip_suffix(suffix.as_str())
                .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
        })
        .max_by_key(|(suffix, _)| suffix.len())
        .map(|(_, servers)| servers)
}

fn resolve_with_rules(query: &[u8], policy: &Policy, sorted: bool) -> Vec<u8> {
    if question_end(query).is_none() || query[2] & 0xf8 != 0 || query.len() > 4096 {
        return failure(query);
    }
    let deadline = Instant::now() + RESOLUTION_DEADLINE;
    let selected = query_name(query).and_then(|name| {
        // Explicit rules are authoritative and use longest-suffix matching.
        if let Some(upstreams) = explicit_servers(policy, &name, sorted) {
            return Some(upstreams);
        }
        // geosite categories contain full domains, root domains, keywords and
        // regular expressions. Prefer the most specific match where several
        // forms cover the same query.
        policy
            .geosite
            .as_ref()
            .and_then(|router| router.select(&name))
    });
    // A classified group is authoritative for the query. In particular, a
    // domestic resolver may intentionally return NOERROR/NODATA for AAAA so
    // domestic names do not leak IPv6 answers from the foreign default group.
    // Fall back only when that selected group has no usable response at all.
    if let Some(upstreams) = selected {
        let servers = upstreams.as_slice();
        if !policy.domestic_upstreams.is_empty() && *upstreams == policy.domestic_upstreams {
            return resolve_domestic(query, servers, deadline);
        }
        if let Some(response) = query_group(query, servers, deadline) {
            return response;
        }
    }
    for group in [&policy.primary, &policy.fallback] {
        if let Some(response) = query_group(query, group, deadline) {
            // A valid negative DNS response (NOERROR/NODATA or NXDOMAIN) is
            // still an authoritative response. Only transport failure should
            // fall through to the next resolver group; otherwise a domestic
            // AAAA filter can be undone by the local/foreign fallback DNS.
            return response;
        }
    }
    failure(query)
}

fn resolve_domestic(query: &[u8], servers: &[SocketAddr], deadline: Instant) -> Vec<u8> {
    let Some(end) = question_end(query) else {
        return failure(query);
    };
    let requested_type = u16::from_be_bytes([query[end - 4], query[end - 3]]);
    if !matches!(requested_type, 1 | 28) {
        // MX, TXT, HTTPS, SRV and other records are never address-family
        // probes. Forward the original question only inside its own group.
        return query_group(query, servers, deadline).unwrap_or_else(|| failure(query));
    }
    let mut a_query = query.to_vec();
    let mut aaaa_query = query.to_vec();
    a_query[end - 4..end - 2].copy_from_slice(&1u16.to_be_bytes());
    aaaa_query[end - 4..end - 2].copy_from_slice(&28u16.to_be_bytes());
    let a_servers = servers.to_vec();
    let aaaa_servers = servers.to_vec();
    let (sender, receiver) = std::sync::mpsc::channel();
    let a_sender = sender.clone();
    thread::spawn(move || {
        let _ = a_sender.send((1u16, query_group(&a_query, &a_servers, deadline)));
    });
    thread::spawn(move || {
        let _ = sender.send((28u16, query_group(&aaaa_query, &aaaa_servers, deadline)));
    });
    let mut a_response = None;
    let mut aaaa_response = None;
    for _ in 0..2 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let Ok((qtype, response)) = receiver.recv_timeout(remaining) else {
            break;
        };
        if qtype == 1 {
            a_response = response;
        } else {
            aaaa_response = response;
        }
    }
    choose_domestic(query, requested_type, a_response, aaaa_response)
}

fn has_terminal(response: &[u8], kind: u16) -> bool {
    let Some(mut cursor) = question_end(response) else {
        return false;
    };
    if response[3] & 15 != 0 {
        return false;
    }
    for _ in 0..u16::from_be_bytes([response[6], response[7]]) {
        let Some((ty, end)) = resource_end(response, cursor) else {
            return false;
        };
        if ty == kind {
            return true;
        }
        cursor = end;
    }
    false
}

fn choose_domestic(query: &[u8], kind: u16, a: Option<Vec<u8>>, aaaa: Option<Vec<u8>>) -> Vec<u8> {
    let answer = if kind == 1 { a.as_ref() } else { aaaa.as_ref() };
    // A missing transport response is different from a negative answer.
    // Never return one family's SOA/NXDOMAIN for a failed sibling request.
    let Some(answer) = answer else {
        return failure(query);
    };
    if kind == 28 && a.as_deref().is_some_and(|m| has_terminal(m, 1)) {
        // Produce an unsigned, non-authoritative NODATA response. Copying a
        // subset of wire-format RRs would invalidate compressed name offsets.
        let mut empty = failure(query);
        empty[3] = 0x80;
        return empty;
    }
    // Preserve the original question, CNAME chain, compression offsets, SOA,
    // and EDNS records of the selected family.
    answer.clone()
}

fn resource_end(packet: &[u8], start: usize) -> Option<(u16, usize)> {
    let mut offset = start;
    loop {
        let length = *packet.get(offset)? as usize;
        if length & 0xc0 == 0xc0 {
            offset = offset.checked_add(2)?;
            break;
        }
        if length == 0 {
            offset += 1;
            break;
        }
        if length > 63 {
            return None;
        }
        offset = offset.checked_add(1 + length)?;
    }
    let record_type = u16::from_be_bytes([*packet.get(offset)?, *packet.get(offset + 1)?]);
    let rdlength =
        u16::from_be_bytes([*packet.get(offset + 8)?, *packet.get(offset + 9)?]) as usize;
    let end = offset.checked_add(10)?.checked_add(rdlength)?;
    (end <= packet.len()).then_some((record_type, end))
}

pub struct Forwarder {
    pub policy: Arc<RwLock<Policy>>,
    stop: Arc<AtomicBool>,
    listeners: Vec<thread::JoinHandle<()>>,
}

impl Forwarder {
    pub fn start(addresses: &[SocketAddr], mut policy: Policy) -> Result<Self, String> {
        policy.rules.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if policy.rules.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err("DNS 分流规则重复".into());
        }
        let policy = Arc::new(RwLock::new(policy));
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        let cache = Arc::new(ResolverCache::default());
        let mut sockets = Vec::new();
        // Bind all endpoints before spawning any worker: failures roll back.
        for address in addresses {
            let udp = UdpSocket::bind(address).map_err(|e| format!("DNS UDP {address}: {e}"))?;
            udp.set_read_timeout(Some(Duration::from_millis(100)))
                .map_err(|e| e.to_string())?;
            let tcp = TcpListener::bind(address).map_err(|e| format!("DNS TCP {address}: {e}"))?;
            tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
            sockets.push((udp, tcp));
        }
        let mut listeners = Vec::new();
        for (udp, tcp) in sockets {
            let udp = Arc::new(udp);
            let (p, s, a, c) = (policy.clone(), stop.clone(), active.clone(), cache.clone());
            listeners.push(thread::spawn(move || {
                let mut buffer = [0; 4097];
                while !s.load(Ordering::Acquire) {
                    let Ok((length, source)) = udp.recv_from(&mut buffer) else {
                        continue;
                    };
                    if !permitted(&p.read().unwrap(), source.ip()) || length > 4096 {
                        continue;
                    }
                    if a.fetch_add(1, Ordering::AcqRel) >= 32 {
                        a.fetch_sub(1, Ordering::AcqRel);
                        let _ = udp.send_to(&failure(&buffer[..length]), source);
                        continue;
                    }
                    let (socket, count, query) =
                        (Arc::downgrade(&udp), a.clone(), buffer[..length].to_vec());
                    let cache = c.clone();
                    let current = p.clone();
                    thread::spawn(move || {
                        let response = resolve_cached(&query, &current.read().unwrap(), &cache);
                        if let Some(socket) = socket.upgrade() {
                            let _ = socket.send_to(&response, source);
                        }
                        count.fetch_sub(1, Ordering::AcqRel);
                    });
                }
            }));
            let (p, s, a, c) = (policy.clone(), stop.clone(), active.clone(), cache.clone());
            listeners.push(thread::spawn(move || {
                while !s.load(Ordering::Acquire) {
                    let Ok((mut stream, source)) = tcp.accept() else {
                        thread::sleep(Duration::from_millis(50));
                        continue;
                    };
                    if !permitted(&p.read().unwrap(), source.ip()) {
                        continue;
                    }
                    if a.fetch_add(1, Ordering::AcqRel) >= 32 {
                        a.fetch_sub(1, Ordering::AcqRel);
                        continue;
                    }
                    let count = a.clone();
                    let current = p.clone();
                    let cache = c.clone();
                    thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut header = [0; 2];
                        if stream.read_exact(&mut header).is_ok() {
                            let length = u16::from_be_bytes(header) as usize;
                            if (12..=4096).contains(&length) {
                                let mut query = vec![0; length];
                                if stream.read_exact(&mut query).is_ok() {
                                    let response =
                                        resolve_cached(&query, &current.read().unwrap(), &cache);
                                    let _ =
                                        stream.write_all(&(response.len() as u16).to_be_bytes());
                                    let _ = stream.write_all(&response);
                                }
                            }
                        }
                        count.fetch_sub(1, Ordering::AcqRel);
                    });
                }
            }));
        }
        Ok(Self {
            policy,
            stop,
            listeners,
        })
    }
}

fn permitted(policy: &Policy, source: IpAddr) -> bool {
    policy
        .allowed_sources
        .as_ref()
        .map_or(source.is_loopback(), |ips| ips.contains(&source))
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for listener in self.listeners.drain(..) {
            let _ = listener.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sorted_listener_and_unsorted_standalone_policy_match_whole_labels() {
        let primary = vec!["192.0.2.1:53".parse().unwrap()];
        let specific = vec!["192.0.2.2:53".parse().unwrap()];
        let mut policy = Policy {
            rules: vec![
                ("example.test".into(), primary.clone()),
                ("a.example.test".into(), specific.clone()),
            ],
            ..Default::default()
        };
        for sorted in [false, true] {
            if sorted {
                policy.rules.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            }
            assert_eq!(
                explicit_servers(&policy, "example.test", sorted),
                Some(&primary)
            );
            assert_eq!(
                explicit_servers(&policy, "www.a.example.test", sorted),
                Some(&specific)
            );
            assert_eq!(
                explicit_servers(&policy, "nota.example.test", sorted),
                Some(&primary)
            );
            assert_eq!(explicit_servers(&policy, "notexample.test", sorted), None);
        }
    }
    fn query() -> Vec<u8> {
        let mut packet = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        packet.extend_from_slice(b"\x03www\x07example\x03com\x00\x00\x01\x00\x01");
        packet
    }
    fn query_for(name: &str) -> Vec<u8> {
        let mut packet = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            packet.push(label.len() as u8);
            packet.extend_from_slice(label.as_bytes());
        }
        packet.extend_from_slice(b"\x00\x00\x01\x00\x01");
        packet
    }
    fn responder(answer: bool) -> (SocketAddr, thread::JoinHandle<()>) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let address = socket.local_addr().unwrap();
        (
            address,
            thread::spawn(move || {
                let mut buffer = [0; 4096];
                let (len, source) = socket.recv_from(&mut buffer).unwrap();
                let mut response = buffer[..len].to_vec();
                response[2] = 0x81;
                response[3] = if answer { 0x80 } else { 0x83 };
                if answer {
                    response[7] = 1;
                    response.extend_from_slice(
                        b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x01\x00\x04\xc0\x00\x02\x01",
                    );
                }
                socket.send_to(&response, source).unwrap();
            }),
        )
    }
    fn responder_ip(ip: [u8; 4]) -> (SocketAddr, thread::JoinHandle<()>) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let address = socket.local_addr().unwrap();
        (
            address,
            thread::spawn(move || {
                let mut buffer = [0; 4096];
                let (len, source) = socket.recv_from(&mut buffer).unwrap();
                let mut response = buffer[..len].to_vec();
                response[2] = 0x81;
                response[3] = 0x80;
                response[7] = 1;
                response.extend_from_slice(b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x01\x00\x04");
                response.extend_from_slice(&ip);
                socket.send_to(&response, source).unwrap();
            }),
        )
    }
    fn responder_nodata() -> (SocketAddr, thread::JoinHandle<()>) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let address = socket.local_addr().unwrap();
        (
            address,
            thread::spawn(move || {
                let mut buffer = [0; 4096];
                let (len, source) = socket.recv_from(&mut buffer).unwrap();
                let mut response = buffer[..len].to_vec();
                response[2] = 0x81;
                response[3] = 0x80; // NOERROR, with zero answers.
                response[6] = 0;
                response[7] = 0;
                socket.send_to(&response, source).unwrap();
            }),
        )
    }
    #[test]
    fn classified_non_address_records_retain_the_question_and_group() {
        for kind in [15u16, 16, 33, 65] {
            let server = UdpSocket::bind("127.0.0.1:0").unwrap();
            server
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let addr = server.local_addr().unwrap();
            let mut packet = query();
            let end = packet.len();
            packet[end - 4..end - 2].copy_from_slice(&kind.to_be_bytes());
            let worker = thread::spawn(move || {
                let mut bytes = [0; 4096];
                let (n, peer) = server.recv_from(&mut bytes).unwrap();
                assert_eq!(bytes[n - 4..n - 2], kind.to_be_bytes());
                bytes[2] = 0x81;
                bytes[3] = 0x80;
                server.send_to(&bytes[..n], peer).unwrap();
            });
            let policy = Policy {
                rules: vec![("example.com".into(), vec![addr])],
                domestic_upstreams: vec![addr],
                ..Default::default()
            };
            let got = resolve(&packet, &policy);
            assert_eq!(got[3] & 15, 0);
            assert_eq!(got[12..], packet[12..]);
            worker.join().unwrap();
        }
    }

    #[test]
    fn family_specific_failures_and_nodata_are_distinct() {
        let packet = query();
        let mut nodata = packet.clone();
        nodata[2] = 0x81;
        nodata[3] = 0x80;
        let failed = choose_domestic(&packet, 1, None, Some(nodata.clone()));
        assert_eq!(failed[3] & 15, 2);
        let mut cname = nodata.clone();
        cname[7] = 1;
        cname.extend_from_slice(b"\xc0\x0c\x00\x05\x00\x01\x00\x00\x00\x1e\x00\x02\xc0\x10");
        assert!(!has_terminal(&cname, 1));
        let mut negative = nodata.clone();
        negative[3] = 0x83;
        let answer = choose_domestic(&packet, 1, Some(negative.clone()), Some(nodata));
        assert_eq!(answer, negative);
    }

    #[test]
    fn cached_ttls_age_without_mutating_edns_flags_or_replaying_zero_ttl() {
        let packet = query();
        let mut msg = packet.clone();
        msg[2] = 0x81;
        msg[3] = 0x80;
        msg[7] = 1;
        msg[11] = 1;
        msg.extend_from_slice(b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x1e\x00\x04\xc0\x00\x02\x01");
        msg.extend_from_slice(b"\x00\x00\x29\x04\xd0\x00\x00\x80\x00\x00\x00");
        let (ttl, positions) = cache_lifetime(&msg).unwrap();
        let now = Instant::now();
        let field = positions[0];
        assert_eq!(ttl, Duration::from_secs(30));
        let entry = CacheEntry {
            response: msg.clone(),
            expires: now + ttl,
            ttl_offsets: positions,
        };
        let aged = entry
            .answer(now + Duration::from_secs(12), &packet)
            .unwrap();
        assert_eq!(&aged[field..field + 4], &18u32.to_be_bytes());
        assert_eq!(aged[msg.len() - 11..], msg[msg.len() - 11..]);
        assert!(entry.answer(now + ttl, &packet).is_none());
        msg[field..field + 4].fill(0);
        assert!(cache_lifetime(&msg).is_none());
    }

    #[test]
    fn node_negative_is_authoritative_and_preserves_original_transaction() {
        let (primary, p) = responder(false);
        let fallback = UdpSocket::bind("127.0.0.1:0").unwrap();
        fallback
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let fallback_address = fallback.local_addr().unwrap();
        let query = query();
        let response = resolve(
            &query,
            &Policy {
                primary: vec![primary],
                fallback: vec![fallback_address],
                ..Default::default()
            },
        );
        assert!(!has_answer(&response));
        assert_eq!(response[..2], query[..2]);
        let mut request = [0; 512];
        assert!(fallback.recv(&mut request).is_err());
        p.join().unwrap();
    }
    #[test]
    fn primary_timeout_falls_back_to_local_dns() {
        let primary = UdpSocket::bind("127.0.0.1:0").unwrap();
        primary
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let (fallback, worker) = responder(true);
        let response = resolve(
            &query(),
            &Policy {
                primary: vec![primary.local_addr().unwrap()],
                fallback: vec![fallback],
                ..Default::default()
            },
        );
        assert!(has_answer(&response));
        worker.join().unwrap();
    }
    #[test]
    fn primary_answer_never_queries_fallback() {
        let (primary, p) = responder(true);
        let fallback = UdpSocket::bind("127.0.0.1:0").unwrap();
        fallback
            .set_read_timeout(Some(Duration::from_millis(80)))
            .unwrap();
        assert!(has_answer(&resolve(
            &query(),
            &Policy {
                primary: vec![primary],
                fallback: vec![fallback.local_addr().unwrap()],
                ..Default::default()
            }
        )));
        assert!(fallback.recv(&mut [0; 64]).is_err());
        p.join().unwrap();
    }
    #[test]
    fn classified_nodata_does_not_fall_through_to_foreign_default() {
        let (domestic, domestic_worker) = responder_nodata();
        let foreign = UdpSocket::bind("127.0.0.1:0").unwrap();
        foreign
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let foreign_address = foreign.local_addr().unwrap();
        let response = resolve(
            &query_for("www.cn.example"),
            &Policy {
                primary: vec![foreign_address],
                rules: vec![("cn.example".into(), vec![domestic])],
                ..Default::default()
            },
        );
        assert!(!has_answer(&response));
        let mut request = [0; 512];
        assert!(foreign.recv(&mut request).is_err());
        domestic_worker.join().unwrap();
    }
    #[test]
    fn longest_domain_rule_is_tried_before_primary() {
        let (rule_server, worker) = responder(true);
        let primary = UdpSocket::bind("127.0.0.1:0").unwrap();
        primary
            .set_read_timeout(Some(Duration::from_millis(80)))
            .unwrap();
        let response = resolve(
            &query(),
            &Policy {
                primary: vec![primary.local_addr().unwrap()],
                rules: vec![("example.com".into(), vec![rule_server])],
                ..Default::default()
            },
        );
        assert!(has_answer(&response));
        assert!(primary.recv(&mut [0; 64]).is_err());
        worker.join().unwrap();
    }
    #[test]
    fn node_resolver_requires_a_complete_group_and_aligns_legacy_spelling() {
        let mut network = crate::NodeNetworkConfig {
            gateway_ipv4: Some("10.88.0.1/24".into()),
            gateway_ipv6: Some("fd88::1/64".into()),
            dns_servers: vec!["fd88:0::1".into(), "fd88::1".into()],
            pmmandns_domestic_upstreams: vec!["192.0.2.53".into(), "[2001:db8::53]:5353".into()],
            pmmandns_foreign_upstreams: vec!["198.51.100.53:53".into()],
            pmmandns_rules: vec![
                RouteRule {
                    suffix: "domain:.cn.example".into(),
                    upstreams: vec!["[2001:db8:0::53]:5353".into(), "192.0.2.53:53".into()],
                },
                RouteRule {
                    suffix: "global.example".into(),
                    upstreams: vec!["198.51.100.53".into()],
                },
            ],
            ..Default::default()
        };
        let policy = node_policy(&network).unwrap().unwrap();
        assert_eq!(policy.listen, vec!["[fd88::1]:53".parse().unwrap()]);
        assert_eq!(policy.domestic_rules, vec!["cn.example"]);
        assert_eq!(policy.foreign_rules, vec!["global.example"]);
        align_node_rule_upstreams(&mut network).unwrap();
        assert_eq!(
            network.pmmandns_rules[0].upstreams,
            network.pmmandns_domestic_upstreams
        );
        assert_eq!(
            network.pmmandns_rules[1].upstreams,
            network.pmmandns_foreign_upstreams
        );
        for targets in [
            vec![],
            vec!["192.0.2.53"],
            vec!["192.0.2.53", "192.0.2.53"],
            vec!["192.0.2.53", "[2001:db8::53]:53"],
            vec!["203.0.113.53"],
        ] {
            network.pmmandns_rules[0].upstreams = targets.into_iter().map(str::to_owned).collect();
            assert!(node_policy(&network).is_err());
            assert!(align_node_rule_upstreams(&mut network).is_err());
        }
    }

    #[test]
    fn equivalent_local_groups_keep_their_original_literal_rule_selection() {
        let mut network = crate::NodeNetworkConfig {
            gateway_ipv4: Some("10.88.0.1/24".into()),
            pmmandns_domestic_upstreams: vec!["127.0.0.1:53".into(), "[::1]:5353".into()],
            pmmandns_foreign_upstreams: vec!["127.0.0.1".into(), "[::1]:5353".into()],
            pmmandns_rules: vec![RouteRule {
                suffix: "global.example".into(),
                upstreams: vec!["[::1]:5353".into(), "127.0.0.1".into()],
            }],
            ..Default::default()
        };
        align_node_rule_upstreams(&mut network).unwrap();
        let policy = node_policy(&network).unwrap().unwrap();
        assert_eq!(policy.foreign_rules, vec!["global.example"]);
        assert!(policy.domestic_rules.is_empty());
        for value in ["::ffff:0.0.0.0", "::ffff:224.0.0.1"] {
            network.pmmandns_domestic_upstreams = vec![value.into()];
            assert!(node_policy(&network).is_err());
        }
    }

    #[test]
    fn gateway_self_reference_is_invalid_on_all_ports_including_non_default_groups() {
        let mut network = crate::NodeNetworkConfig {
            gateway_ipv4: Some("10.88.0.1/24".into()),
            gateway_ipv6: Some("fd88::1/64".into()),
            dns_servers: vec!["10.88.0.1".into()],
            pmmandns_foreign_upstreams: vec!["198.51.100.53".into()],
            ..Default::default()
        };
        for value in [
            "10.88.0.1",
            "10.88.0.1:5353",
            "[::ffff:10.88.0.1]:5353",
            "[fd88:0::1]:853",
        ] {
            network.pmmandns_domestic_upstreams = vec![value.into()];
            assert!(node_policy(&network).unwrap_err().contains("网关"));
        }
        network.pmmandns_domestic_upstreams = vec!["192.0.2.53:5353".into()];
        assert!(node_policy(&network).unwrap().is_some());
        network.dns_servers.push("203.0.113.53".into());
        assert!(node_policy(&network).is_err());
    }

    #[test]
    fn node_dns_defaults_legacy_groups_and_external_resolvers_stay_compatible() {
        let mut network = crate::NodeNetworkConfig {
            gateway_ipv4: Some("10.88.0.1/24".into()),
            dns_servers: vec!["198.51.100.53".into()],
            ..Default::default()
        };
        assert!(!network.apply_managed_dns_defaults());
        assert!(node_policy(&network).unwrap().is_none());
        network.dns_servers.clear();
        network.pmmandns_upstreams = vec!["192.0.2.53".into()];
        network.pmmandns_foreign_upstreams = vec!["198.51.100.53".into()];
        network.pmmandns_domestic_rules = vec!["cn.example".into()];
        network.pmmandns_rules = vec![RouteRule {
            suffix: "legacy.example".into(),
            upstreams: vec!["192.0.2.53:53".into()],
        }];
        let policy = node_policy(&network).unwrap().unwrap();
        assert_eq!(policy.listen, vec!["10.88.0.1:53".parse().unwrap()]);
        assert_eq!(policy.domestic_upstreams, network.pmmandns_upstreams);
        assert_eq!(policy.foreign_upstreams, network.pmmandns_foreign_upstreams);
        assert_eq!(policy.domestic_rules, vec!["cn.example", "legacy.example"]);
        network
            .pmmandns_foreign_rules
            .push("DOMAIN:LEGACY.example".into());
        assert!(node_policy(&network).unwrap_err().contains("重复"));
        network.pmmandns_foreign_rules.clear();
        network.pmmandns_geosite_enabled = true;
        assert!(node_policy(&network).is_err());
    }

    #[test]
    fn mrouter_groups_compile_with_foreign_default_and_domain_prefixes() {
        let (primary, rules) = compile_groups(
            &[],
            &["114.114.114.114:53".into()],
            &["1.1.1.1:53".into()],
            &["domain:cn.example".into()],
            &["example.com".into()],
            "foreign",
            &[],
        )
        .unwrap();
        assert_eq!(primary, vec!["1.1.1.1:53".parse().unwrap()]);
        assert!(rules.iter().any(|(suffix, _)| suffix == "cn.example"));
        assert!(rules.iter().any(|(suffix, _)| suffix == "example.com"));
    }
    #[test]
    fn forwarder_sends_domestic_and_foreign_queries_to_the_matching_group() {
        let (domestic, domestic_worker) = responder_ip([192, 0, 2, 11]);
        let (foreign, foreign_worker) = responder_ip([192, 0, 2, 22]);
        let (primary, rules) = compile_groups(
            &[],
            &[domestic.to_string()],
            &[foreign.to_string()],
            &["domain:cn.example".into()],
            &["domain:global.example".into()],
            "foreign",
            &[],
        )
        .unwrap();
        let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let forwarder = Forwarder::start(
            &[address],
            Policy {
                primary,
                rules,
                ..Default::default()
            },
        )
        .unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        for (name, expected) in [
            ("www.cn.example", [192, 0, 2, 11]),
            ("www.global.example", [192, 0, 2, 22]),
        ] {
            client.send_to(&query_for(name), address).unwrap();
            let mut response = [0; 4096];
            let (length, _) = client.recv_from(&mut response).unwrap();
            assert!(has_answer(&response[..length]));
            assert_eq!(&response[length - 4..length], expected.as_slice());
        }
        drop(forwarder);
        domestic_worker.join().unwrap();
        foreign_worker.join().unwrap();
    }

    #[test]
    fn geosite_matchers_route_full_suffix_and_keyword_domains() {
        let (full, full_worker) = responder_ip([192, 0, 2, 31]);
        let (suffix, suffix_worker) = responder_ip([192, 0, 2, 32]);
        let (keyword, keyword_worker) = responder_ip([192, 0, 2, 33]);
        let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let forwarder = Forwarder::start(
            &[address],
            Policy {
                primary: vec![suffix],
                geosite: Some(Arc::new(
                    crate::geosite::Router::compile(&[
                        (
                            vec![crate::geosite::Rule {
                                matcher: crate::geosite::Matcher::Full("full.example".into()),
                            }],
                            vec![full],
                        ),
                        (
                            vec![crate::geosite::Rule {
                                matcher: crate::geosite::Matcher::Keyword("needle".into()),
                            }],
                            vec![keyword],
                        ),
                    ])
                    .unwrap(),
                )),
                ..Default::default()
            },
        )
        .unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        for (name, expected) in [
            ("full.example", [192, 0, 2, 31]),
            ("www.needle.example", [192, 0, 2, 33]),
            ("www.example.com", [192, 0, 2, 32]),
        ] {
            client.send_to(&query_for(name), address).unwrap();
            let mut response = [0; 4096];
            let (length, _) = client.recv_from(&mut response).unwrap();
            assert_eq!(&response[length - 4..length], expected.as_slice());
        }
        drop(forwarder);
        full_worker.join().unwrap();
        suffix_worker.join().unwrap();
        keyword_worker.join().unwrap();
    }
    #[test]
    fn malformed_queries_and_wrong_questions_are_rejected() {
        assert_eq!(failure(&[]).len(), 12);
        let q = query();
        let mut r = q.clone();
        r[2] |= 0x80;
        assert!(matches_query(&q, &r));
        r[13] ^= 1;
        assert!(!matches_query(&q, &r));
        assert!(endpoint("0.0.0.0:53").is_err());
        assert!(endpoint("127.0.0.1:0").is_err());
    }
}
