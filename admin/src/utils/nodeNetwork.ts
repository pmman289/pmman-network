import type { NodeNetworkConfig } from '../types';
import { byteLength, endpointPort, validIP, validCIDR, splitList } from './validation';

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
  if (!domain || /[\s=]/.test(domain)) throw new Error('域名规则不能为空或包含空格及等号');
  return domain;
}
function upstreams(value: string) {
  const items = splitList(value);
  if (items.length > 4) throw new Error('每组 DNS 上游最多 4 个地址');
  if (items.some((v) => !validIP(v) && !endpointPort(v, true)))
    throw new Error('DNS 上游请填写 IP、IP:端口或 [IPv6]:端口');
  return items;
}
export function buildNetwork(form: NetworkDraft, original?: NodeNetworkConfig): NodeNetworkConfig {
  const gateway_ipv4 = form.gateway_ipv4.trim() || null;
  const gateway_ipv6 = form.gateway_ipv6.trim() || null;
  if (gateway_ipv4 && (!validCIDR(gateway_ipv4, 4) || !Number(gateway_ipv4.split('/')[1])))
    throw new Error('请输入有效的 IPv4 网关 CIDR');
  if (gateway_ipv6 && (!validCIDR(gateway_ipv6, 6) || !Number(gateway_ipv6.split('/')[1])))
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
  return {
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
