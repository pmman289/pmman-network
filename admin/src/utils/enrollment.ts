import type { NodeEnrollment } from '../types';
import { validHost, validIP } from './validation';

export function deploymentDefaults(origin: string) {
  return {
    node_id: '',
    name: '',
    region: '',
    route_table: '',
    connectable: true,
    master_url: origin,
    interface: 'pmman0',
    wireguard_endpoint: '',
    probe_endpoint: '',
    probe_listen: '0.0.0.0:51840',
  };
}
export type Deployment = ReturnType<typeof deploymentDefaults>;

export function masterOrigin(value: string) {
  if (
    value.length > 2048 ||
    !/^https?:\/\/(?:\[[\da-f:.]+\]|[a-z0-9.-]+)(?::\d{1,5})?\/?$/i.test(value)
  )
    throw new Error('请填写规范的主控根地址');
  const url = new URL(value);
  if (url.port === '0' || !(url.hostname.startsWith('[') || validHost(url.hostname)))
    throw new Error('主机名或端口无效');
  const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname);
  const secure = url.protocol === 'https:' || (local && url.protocol === 'http:');
  if (!secure || url.username || url.password || url.pathname !== '/' || url.search || url.hash)
    throw new Error('主控需要 HTTPS 根地址，仅本机回环可用 HTTP');
  return url.origin;
}
function quoteShell(value: string) {
  return "'" + value.replaceAll("'", "'\"'\"'") + "'";
}
function quoteEnvironment(value: string) {
  if (/\p{Cc}/u.test(value)) throw new Error('节点配置包含无效控制字符');
  return '"' + value.replace(/[\\"$`]/g, (c) => '\\' + c) + '"';
}

function locations(nodeId: string) {
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(nodeId)) throw new Error('节点 ID 无效');
  const service = 'pmman-network-node-' + nodeId;
  return { service, install: '/opt/' + service, state: '/var/lib/' + service };
}

export function environmentFile({ node, node_token }: NodeEnrollment, form: Deployment) {
  const path = locations(node.nodeId);
  const network = node.network;
  const values: Record<string, string> = {
    PMMAN_NODE_ID: node.nodeId,
    PMMAN_NODE_NAME: node.name,
    PMMAN_NODE_REGION: node.region ?? '',
    PMMAN_NODE_TOKEN: node_token,
    PMMAN_MASTER_URL: masterOrigin(form.master_url),
    PMMAN_PROBE_ENDPOINT: form.probe_endpoint.trim(),
    PMMAN_PROBE_LISTEN: form.probe_listen.trim(),
    PMMAN_WG_ENDPOINT: form.wireguard_endpoint.trim(),
    PMMAN_WG_INTERFACE: form.interface.trim(),
    PMMAN_WG_IPV4_ADDRESS: network.gateway_ipv4 ?? '',
    PMMAN_WG_IPV6_ADDRESS: network.gateway_ipv6 ?? '',
    PMMAN_WG_PRIVATE_KEY_FILE: path.state + '/wireguard-private.key',
    PMMAN_WG_CLI: 'wg',
    PMMAN_IP_CLI: 'ip',
    PMMAN_ROUTE_TABLE: node.routeTable ?? '',
    PMMAN_DNS_IPV4: network.dns_servers.find((ip) => validIP(ip, 4)) ?? '',
    PMMAN_DNS_IPV6: network.dns_servers.find((ip) => validIP(ip, 6)) ?? '',
    PMMAN_DNS_UPSTREAMS: network.pmmandns_upstreams.join(','),
    PMMAN_DNS_DOMESTIC_UPSTREAMS: network.pmmandns_domestic_upstreams.join(','),
    PMMAN_DNS_FOREIGN_UPSTREAMS: network.pmmandns_foreign_upstreams.join(','),
    PMMAN_DNS_DEFAULT_GROUP: network.pmmandns_default_group || 'foreign',
    PMMAN_DNS_DOMESTIC_RULES_FILE: path.install + '/domestic.dns',
    PMMAN_DNS_FOREIGN_RULES_FILE: path.install + '/foreign.dns',
    PMMAN_NODE_BINARY: path.install + '/pmman-node',
    PMMAN_NODE_VERSION_FILE: path.state + '/version',
    PMMAN_SERVICE_NAME: path.service,
  };
  return [
    '# systemd EnvironmentFile. Keep private. Do not source in a shell.',
    ...Object.entries(values).map(([key, value]) => key + '=' + quoteEnvironment(value)),
    '',
  ].join('\n');
}

export function deploymentScript(enrollment: NodeEnrollment, form: Deployment) {
  const { node, node_token } = enrollment;
  const path = locations(node.nodeId);
  const url = masterOrigin(form.master_url) + '/v1/nodes/' + node.nodeId + '/resource';
  const rules = (values: string[]) => quoteShell(values.join('\n'));
  // Keep credentials out of process arguments, response headers and redirects.
  // Stage files with restrictive permissions before publishing the service.
  return `#!/usr/bin/env bash
set +x
set -euo pipefail
umask 077
if [[ "$EUID" != 0 ]]; then echo '请使用 root 执行此脚本' >&2; exit 1; fi
for command in curl sha256sum install systemctl wg ip awk mktemp tr tail; do
  command -v "$command" >/dev/null || { echo "缺少命令 $command" >&2; exit 1; }
done
install_dir=${quoteShell(path.install)}
state_dir=${quoteShell(path.state)}
service=${quoteShell(path.service + '.service')}
unit="/etc/systemd/system/$service"
if [[ -L "$install_dir" || -L "$state_dir" || -e "$unit" || -L "$unit" ]] || systemctl cat "$service" >/dev/null 2>&1; then
  echo '检测到目录链接或同名系统服务，请核对后手动部署。' >&2
  exit 1
fi
install -d -m 0700 "$install_dir" "$state_dir"
tmp=$(mktemp -d "$install_dir/.enroll.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT

printf '%s\\n' ${quoteShell('X-PMMAN-NODE-TOKEN: ' + node_token)} | \\
  curl -q --fail --silent --show-error --retry 3 --connect-timeout 15 --max-time 180 \\
  --header @- --dump-header "$tmp/headers" --output "$tmp/pmman-node" ${quoteShell(url)}
expected=$(awk 'tolower($1)=="x-pmman-node-sha256:" {print $2}' "$tmp/headers" | tr -d '\\r' | tail -n 1)
version=$(awk 'tolower($1)=="x-pmman-node-version:" {print $2}' "$tmp/headers" | tr -d '\\r' | tail -n 1)
actual=$(sha256sum "$tmp/pmman-node" | awk '{print $1}')
[[ -n "$expected" && -n "$version" && "$actual" == "$expected" ]] || { echo '节点资源校验失败' >&2; exit 1; }
printf '%s\\n' "$version" > "$tmp/version"
printf '%s\\n' ${rules(node.network.pmmandns_domestic_rules)} > "$tmp/domestic.dns"
printf '%s\\n' ${rules(node.network.pmmandns_foreign_rules)} > "$tmp/foreign.dns"
printf '%s' ${quoteShell(environmentFile(enrollment, form))} > "$tmp/node.env"
cat > "$tmp/service" <<EOF
[Unit]
Description=Pmman Network node
After=network-online.target
Wants=network-online.target
[Service]
EnvironmentFile=$install_dir/node.env
ExecStart=$install_dir/pmman-node
KillMode=control-group
TimeoutStopSec=45s
Restart=on-failure
RestartSec=3
[Install]
WantedBy=multi-user.target
EOF
chmod 0755 "$tmp/pmman-node"
mv -f -- "$tmp/pmman-node" "$install_dir/pmman-node"
install -m 0600 "$tmp/version" "$state_dir/version"
install -m 0600 "$tmp/domestic.dns" "$tmp/foreign.dns" "$tmp/node.env" "$install_dir/"
install -m 0644 "$tmp/service" "$unit"
systemctl daemon-reload
systemctl enable "$service"
systemctl restart "$service"
echo "已启动 $service，请在管理控制台确认节点心跳"
`;
}
