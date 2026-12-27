import type {
  AddressFamily,
  ClientSnapshot,
  NodeInfo,
  NodeRateLimit,
  PortForwardEntry,
  PortForwardProtocol,
  TrafficMode,
} from "../types/client.ts";

export function modesFor(status: ClientSnapshot, family: AddressFamily) {
  const modes: TrafficMode[] = ["internal"];
  if (family === "ipv4" ? status.allowIpv4Split : status.allowIpv6Split)
    modes.push("split");
  if (family === "ipv4" ? status.allowIpv4Global : status.allowIpv6Global)
    modes.push("global");
  return modes;
}
export function isConnected(s: ClientSnapshot) {
  return (
    s.authenticated && s.state === "connected" && s.tunnelMode === "wireguard"
  );
}
export function displayAddress(address?: string | null) {
  return address?.split("/", 1)[0] || "";
}
export function endpoint(host: string, port: number) {
  const address = displayAddress(host);
  return address.includes(":") && !address.startsWith("[")
    ? `[${address}]:${port}`
    : `${address}:${port}`;
}
export function elapsedTime(milliseconds: number) {
  const seconds = Math.max(0, Math.floor(milliseconds / 1000));
  return [
    Math.floor(seconds / 3600),
    Math.floor(seconds / 60) % 60,
    seconds % 60,
  ]
    .map((v) => String(v).padStart(2, "0"))
    .join(":");
}
export function bytes(value: number) {
  if (value < 1024) return `${value} B`;
  if (value < 1024 ** 2) return `${(value / 1024).toFixed(1)} KiB`;
  if (value < 1024 ** 3) return `${(value / 1024 ** 2).toFixed(1)} MiB`;
  return `${(value / 1024 ** 3).toFixed(2)} GiB`;
}
export function rateLimit(limit: NodeRateLimit | null) {
  if (!limit) return "未提供限速信息";
  const speed = (mbps: number) => (mbps ? `${mbps} Mbps` : "不限");
  return limit.downloadMbps || limit.uploadMbps
    ? `上行 ${speed(limit.uploadMbps)} · 下行 ${speed(limit.downloadMbps)}`
    : "不限速";
}
export function latency(node: NodeInfo) {
  if (!node.healthy) return node.nodeHealthy ? "探测不可达" : "不可用";
  return node.latencyMs == null ? "待探测" : `${node.latencyMs} ms`;
}

export function nodeGroups(
  nodes: NodeInfo[],
  filter: string,
  order?: ReadonlyMap<string, number>,
) {
  const match = filter.trim().toLocaleLowerCase();
  const sorted = nodes
    .filter((n) =>
      [n.name, n.region, n.entryId, n.physicalNodeId].some((part) =>
        part?.toLocaleLowerCase().includes(match),
      ),
    )
    .sort(
      (a, b) =>
        (order?.get(a.entryId) ?? Infinity) -
          (order?.get(b.entryId) ?? Infinity) ||
        Number(b.healthy) - Number(a.healthy) ||
        (a.latencyMs ?? Infinity) - (b.latencyMs ?? Infinity) ||
        a.sortOrder - b.sortOrder ||
        a.entryId.localeCompare(b.entryId),
    );
  const groups = new Map<string, NodeInfo[]>();
  for (const node of sorted) {
    const region = node.region || "未标注区域";
    const items = groups.get(region) ?? [];
    items.push(node);
    groups.set(region, items);
  }
  return Array.from(groups, ([region, entries]) => ({ region, entries }));
}

// Access entries and forwarding pools have independent IDs. A physical node
// can host several access entries; use its best measured healthy RTT.
export function forwardChoices(nodes: NodeInfo[], entries: PortForwardEntry[]) {
  const measurements = new Map<string, number>();
  for (const node of nodes) {
    if (node.healthy && node.latencyMs != null)
      measurements.set(
        node.physicalNodeId,
        Math.min(
          measurements.get(node.physicalNodeId) ?? Infinity,
          node.latencyMs,
        ),
      );
  }
  return entries
    .filter(
      (item) =>
        item.enabled &&
        item.node_healthy &&
        item.available_ports > 0 &&
        item.protocols.length,
    )
    .map((item) => ({
      ...item,
      latencyMs: measurements.get(item.node_id) ?? null,
    }))
    .sort(
      (a, b) =>
        (a.latencyMs ?? Infinity) - (b.latencyMs ?? Infinity) ||
        a.name.localeCompare(b.name),
    );
}
export function supports(
  entry: PortForwardEntry,
  protocols: PortForwardProtocol[],
) {
  return (
    protocols.length > 0 && protocols.every((p) => entry.protocols.includes(p))
  );
}
export function validPort(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= 1 &&
    value <= 65535
  );
}
export function validateNewPassword(password: string, confirmation: string) {
  const length = new TextEncoder().encode(password).length;
  if (length < 6 || length > 256)
    return "密码长度须为 6 到 256 个 UTF-8 字节。";
  return password === confirmation ? "" : "两次输入的密码不一致。";
}
