import type { NodeNetworkConfig } from '../types';
import { byteLength, endpointPort, validIP, validCIDR, unicastIP, splitList } from './validation';

export function networkDraft(config?: NodeNetworkConfig) {
  const list = (values?: string[]) => values?.join(', ') ?? '';
  return {
    gateway_ipv4: config?.gateway_ipv4 ?? '',
    gateway_ipv6: config?.gateway_ipv6 ?? '',
    dns_servers: list(config?.dns_servers),
    pmmandns_upstreams: list(config?.pmmandns_upstreams),
    pmmandns_domestic_upstreams: list(config?.pmmandns_domestic_upstreams),
    pmmandns_foreign_upstreams: list(config?.pmmandns_foreign_upstreams),
    pmmandns_domestic_rules: config?.pmmandns_domestic_rules?.join('\n') ?? '',
    pmmandns_foreign_rules: config?.pmmandns_foreign_rules?.join('\n') ?? '',
    pmmandns_default_group: config?.pmmandns_default_group || 'foreign',
    pmmandns_geosite_enabled: config?.pmmandns_geosite_enabled ?? false,
    pmmandns_rules:
      config?.pmmandns_rules
        ?.map((rule) => `${rule.suffix}=${rule.upstreams.join(',')}`)
        .join('\n') ?? '',
  };
}
export type NetworkDraft = ReturnType<typeof networkDraft>;

// Empty DNS fields with a gateway still enable the master's managed resolver.
export function needsGeosite(config: NetworkDraft) {
  return Boolean(
    config.gateway_ipv4.trim() ||
    config.gateway_ipv6.trim() ||
    config.dns_servers.trim() ||
    config.pmmandns_geosite_enabled,
  );
}

export function checkIdentity(name: string, region: string) {
  if (
    !name.trim() ||
    [name, region].some((text) => byteLength(text.trim()) > 128 || /\p{Cc}/u.test(text))
  ) {
    throw new Error('请填写名称，名称和区域不能包含控制字符，各最多 128 个 UTF-8 字节');
  }
}
export function checkEndpoints(wg: string, probe: string) {
  const wgPort = endpointPort(wg);
  const probePort = endpointPort(probe);
  if (!wgPort || !probePort)
    throw new Error('WireGuard 和探测地址需要域名或 IP 加端口，IPv6 地址使用方括号');
  if (wgPort === probePort) throw new Error('WireGuard 与探测地址的端口必须不同');
}
function lines(value: string) {
  return value
    .split(/\r?\n/)
    .map((v) => v.trim())
    .filter((v) => v && !v.startsWith('#'));
}
function suffix(value: string) {
  const domain = value
    .replace(/^domain:/i, '')
    .replace(/^\.+/, '')
    .trim();
  if (
    domain.length > 253 ||
    domain.split('.').some((label) => !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(label))
  )
    throw new Error('请填写有效的域名后缀，例如 example.com 或 domain:example.com');
  return domain;
}
function upstreams(value: string) {
  const items = splitList(value);
  if (items.length > 4) throw new Error('每组 DNS 上游最多 4 个地址');
  return items;
}
function canonicalIP(value: string) {
  return value.includes(':') ? new URL('https://[' + value + ']/').hostname.slice(1, -1) : value;
}
export function replacesGateway(previous: NodeNetworkConfig, next: NodeNetworkConfig) {
  return (['gateway_ipv4', 'gateway_ipv6'] as const).some((field) => {
    const before = previous[field]?.split('/')[0];
    const after = next[field]?.split('/')[0];
    return Boolean(before && (!after || canonicalIP(before) !== canonicalIP(after)));
  });
}
function resolverIP(value: string) {
  const ip = canonicalIP(value);
  // Go's resolver unmaps IPv4-mapped IPv6 before comparing destinations.
  const mapped = /^::ffff:([0-9a-f]+):([0-9a-f]+)$/.exec(ip);
  if (!mapped) return ip;
  return mapped
    .slice(1)
    .flatMap((word) => [parseInt(word, 16) >> 8, parseInt(word, 16) & 255])
    .join('.');
}
function groupKey(values: string[], gateways: Set<string>) {
  return values
    .map((value) => {
      const bare = validIP(value);
      const port = bare ? 53 : endpointPort(value, true);
      const host = bare ? value : value.slice(0, value.lastIndexOf(':')).replace(/^\[|\]$/g, '');
      const ip = port ? resolverIP(host) : '';
      if (!port || !unicastIP(ip))
        throw new Error('DNS 上游请填写有效的单播 IP、IP:端口或 [IPv6]:端口');
      if (gateways.has(ip)) throw new Error('DNS 上游不能指向本节点的网关地址，即使端口不同');
      return ip + '#' + port;
    })
    .sort()
    .join(',');
}
function checkNodeDNS(network: NodeNetworkConfig) {
  const gateways = [network.gateway_ipv4, network.gateway_ipv6].flatMap((cidr) =>
    cidr ? [canonicalIP(cidr.split('/')[0])] : [],
  );
  const listeners = network.dns_servers.map(canonicalIP);
  const legacy = network.pmmandns_upstreams;
  const domestic = network.pmmandns_domestic_upstreams;
  const foreign = network.pmmandns_foreign_upstreams;
  const explicit = legacy.length || domestic.length || foreign.length;
  const useDefaults =
    !explicit &&
    gateways.length &&
    (!listeners.length || listeners.some((ip) => gateways.includes(ip)));
  const suffixes = [...network.pmmandns_domestic_rules, ...network.pmmandns_foreign_rules];
  if (suffixes.length > 50000) throw new Error('国内外域名规则最多 50000 条');
  if (
    !useDefaults &&
    !explicit &&
    !suffixes.length &&
    !network.pmmandns_rules.length &&
    !network.pmmandns_geosite_enabled
  )
    return; // An explicit external resolver does not run pmmandns.
  if (!gateways.length || listeners.some((ip) => !gateways.includes(ip)))
    throw new Error(
      '托管 DNS 只能监听本节点网关。网关变更后请同步修改 DNS 监听地址，或留空自动使用网关',
    );
  if (
    !useDefaults &&
    (!legacy.length || network.pmmandns_geosite_enabled) &&
    (!domestic.length || !foreign.length)
  )
    throw new Error('请同时配置国内和国外 DNS 上游。启用 Geosite 时不能只填兼容默认上游');
  if (!['', 'domestic', 'foreign'].includes(network.pmmandns_default_group.trim().toLowerCase()))
    throw new Error('请选择有效的默认 DNS 分组');
  const gatewayIPs = new Set(gateways.map(resolverIP));
  // Mirror apply_managed_dns_defaults only for validation. Keep empty fields
  // empty in the request so the master remains the owner of automatic defaults.
  const fallback = groupKey(legacy, gatewayIPs);
  const groups = [
    groupKey(useDefaults ? ['223.5.5.5', '114.114.114.114'] : domestic, gatewayIPs) || fallback,
    groupKey(useDefaults ? ['8.8.8.8', '1.1.1.1'] : foreign, gatewayIPs) || fallback,
  ];
  for (const rule of network.pmmandns_rules) {
    if (!groups.includes(groupKey(rule.upstreams, gatewayIPs)))
      throw new Error(
        '规则「' + rule.suffix + '」的上游必须与国内或国外 DNS 组的全部地址和端口一致',
      );
    suffixes.push(rule.suffix);
  }
  const seen = new Set<string>();
  for (const name of suffixes) {
    const key = name.toLowerCase();
    if (seen.has(key)) throw new Error('DNS 域名规则重复「' + name + '」');
    seen.add(key);
  }
}
export function buildNetwork(form: NetworkDraft, original?: NodeNetworkConfig): NodeNetworkConfig {
  const gateway_ipv4 = form.gateway_ipv4.trim() || null;
  const gateway_ipv6 = form.gateway_ipv6.trim() || null;
  if (original?.gateway_ipv4 && !gateway_ipv4)
    throw new Error('已配置的 IPv4 网关不能直接清空，请填写新的 IPv4 网关地址进行迁移');
  if (original?.gateway_ipv6 && !gateway_ipv6)
    throw new Error('已配置的 IPv6 网关不能直接清空，请填写新的 IPv6 网关地址进行迁移');
  if (
    gateway_ipv4 &&
    (!validCIDR(gateway_ipv4, 4) ||
      !Number(gateway_ipv4.split('/')[1]) ||
      !unicastIP(gateway_ipv4.split('/')[0]))
  )
    throw new Error('请输入有效的 IPv4 网关 CIDR');
  if (
    gateway_ipv6 &&
    (!validCIDR(gateway_ipv6, 6) ||
      !Number(gateway_ipv6.split('/')[1]) ||
      !unicastIP(gateway_ipv6.split('/')[0]))
  )
    throw new Error('请输入有效的 IPv6 网关 CIDR');
  const dns_servers = splitList(form.dns_servers);
  if (dns_servers.some((value) => !validIP(value)))
    throw new Error('DNS 监听地址应为不带前缀的 IPv4 或 IPv6 地址');
  const rules = lines(form.pmmandns_rules).map((line, index) => {
    const [domain, targets, extra] = line.split('=');
    if (!targets || extra !== undefined || !splitList(targets).length)
      throw new Error(`第 ${index + 1} 条精确规则格式有误，请使用 域名=上游地址`);
    return { suffix: suffix(domain), upstreams: upstreams(targets) };
  });
  const network: NodeNetworkConfig = {
    gateway_ipv4,
    gateway_ipv6,
    dns_servers,
    pmmandns_geosite_enabled: form.pmmandns_geosite_enabled,
    pmmandns_upstreams: upstreams(form.pmmandns_upstreams),
    pmmandns_domestic_upstreams: upstreams(form.pmmandns_domestic_upstreams),
    pmmandns_foreign_upstreams: upstreams(form.pmmandns_foreign_upstreams),
    pmmandns_domestic_rules: lines(form.pmmandns_domestic_rules).map(suffix),
    pmmandns_foreign_rules: lines(form.pmmandns_foreign_rules).map(suffix),
    pmmandns_default_group: form.pmmandns_default_group,
    pmmandns_rules: rules,
    // Existing clients may still depend on master-managed split routes.
    ipv4_split_routes: original?.ipv4_split_routes ?? null,
    ipv6_split_routes: original?.ipv6_split_routes ?? null,
  };
  checkNodeDNS(network);
  return network;
}
export function validRouteTable(value: string) {
  if (!value) return true;
  if (/^0(?:\d+$|x)/i.test(value)) return false;
  if (!/^[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}$/.test(value)) return false;
  if (['main', 'default', 'local', 'all', 'unspec'].includes(value.toLowerCase())) return false;
  return (
    !/^\d+$/.test(value) ||
    (![0, 253, 254, 255].includes(Number(value)) && Number(value) <= 4294967295)
  );
}
export const routeTableRule = {
  validator: (_rule: unknown, value: string, done: (cause?: Error) => void) =>
    done(
      validRouteTable(value)
        ? undefined
        : new Error('请输入独立路由表名或编号，不能以点或短横线开头，禁止系统保留表'),
    ),
  trigger: 'blur',
};
