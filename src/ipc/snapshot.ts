import type {
  ClientSnapshot,
  ClientUpdate,
  ConnectionPhase,
  NodeInfo,
  NodeRateLimit,
  PeerStatus,
  PortForward,
  PortForwardEntry,
  PortForwardProtocol,
  TrafficMode,
  TrafficStats,
} from "../types/client.ts";

type Fields = Record<string, unknown>;

function invalid(): never {
  throw new Error("后台服务返回的状态格式有误，请刷新重试。");
}
function fields(value: unknown): Fields {
  if (!value || typeof value !== "object" || Array.isArray(value)) invalid();
  return value as Fields;
}
function string(value: unknown, fallback?: string) {
  if (value == null && fallback != null) return fallback;
  return typeof value === "string" ? value : invalid();
}
function optional(value: unknown) {
  return value == null ? null : string(value);
}
function flag(value: unknown, fallback = false) {
  if (value == null) return fallback;
  return typeof value === "boolean" ? value : invalid();
}
function number(value: unknown, fallback = 0) {
  if (value == null) return fallback;
  return typeof value === "number" && Number.isInteger(value) && value >= 0
    ? value
    : invalid();
}
function latency(value: unknown) {
  return value == null ? null : number(value);
}
function list<T>(value: unknown, parse: (item: unknown) => T): T[] {
  if (value == null) return [];
  return Array.isArray(value) ? value.map((item) => parse(item)) : invalid();
}
function member<T extends string>(value: unknown, options: readonly T[]): T {
  return options.find((item) => item === value) ?? invalid();
}
function protocol(value: unknown): PortForwardProtocol {
  return member(value, ["tcp", "udp"]);
}
function mode(value: unknown): TrafficMode {
  return member(value || "internal", ["internal", "split", "global"]);
}
function limit(value: unknown): NodeRateLimit | null {
  if (value == null) return null;
  const data = fields(value);
  return {
    uploadMbps: number(data.uploadMbps),
    downloadMbps: number(data.downloadMbps),
  };
}
function traffic(value: unknown): TrafficStats | null {
  if (value == null) return null;
  const data = fields(value);
  return {
    nodeTxBytes: number(data.nodeTxBytes),
    nodeRxBytes: number(data.nodeRxBytes),
    p2pDirectTxBytes: number(data.p2pDirectTxBytes),
    p2pDirectRxBytes: number(data.p2pDirectRxBytes),
    p2pRelayTxBytes: number(data.p2pRelayTxBytes),
    p2pRelayRxBytes: number(data.p2pRelayRxBytes),
  };
}
function node(value: unknown): NodeInfo {
  const data = fields(value);
  const nodeId = string(data.nodeId);
  const healthy = flag(data.healthy);
  const sortOrder = data.sortOrder ?? 0;
  if (!nodeId || typeof sortOrder !== "number" || !Number.isInteger(sortOrder))
    invalid();
  return {
    nodeId,
    entryId: optional(data.entryId) || nodeId,
    physicalNodeId: optional(data.physicalNodeId) || nodeId,
    name: string(data.name),
    wireguardEndpoint: string(data.wireguardEndpoint ?? data.endpoint, ""),
    probeEndpoint: string(data.probeEndpoint, ""),
    probeMode: member(data.probeMode ?? "udp", ["udp", "icmp"]),
    region: optional(data.region),
    healthy,
    nodeHealthy: flag(data.nodeHealthy, healthy),
    latencyMs: latency(data.latencyMs),
    sortOrder,
    rateLimit: limit(data.rateLimit),
  };
}
function peer(value: unknown): PeerStatus {
  const data = fields(value);
  return {
    deviceId: string(data.deviceId),
    username: string(data.username),
    ipv4: string(data.ipv4),
    ipv6: string(data.ipv6),
    path: member(data.path, ["idle", "probing", "direct", "relay"]),
    latencyMs: latency(data.latencyMs),
    directRxBytes: number(data.directRxBytes),
    directTxBytes: number(data.directTxBytes),
    relayRxBytes: number(data.relayRxBytes),
    relayTxBytes: number(data.relayTxBytes),
    fallbackCount: number(data.fallbackCount),
    lastActivityMs: latency(data.lastActivityMs),
  };
}
function forwardEntry(value: unknown): PortForwardEntry {
  const data = fields(value);
  return {
    entry_id: string(data.entry_id),
    node_id: string(data.node_id),
    name: string(data.name),
    public_address: string(data.public_address),
    hostname: optional(data.hostname),
    family: member(data.family, ["ipv4", "ipv6"]),
    protocols: list(data.protocols, protocol),
    port_ranges: list(data.port_ranges, (r) => ({
      start: number(fields(r).start),
      end: number(fields(r).end),
    })),
    reserved_ports: list(data.reserved_ports, number),
    enabled: flag(data.enabled),
    node_healthy: flag(data.node_healthy),
    total_ports: number(data.total_ports),
    allocated_ports: number(data.allocated_ports),
    available_ports: number(data.available_ports),
  };
}
function forward(value: unknown): PortForward {
  const data = fields(value);
  return {
    forward_id: string(data.forward_id),
    user_id: string(data.user_id),
    username: string(data.username),
    device_id: string(data.device_id),
    entry_id: string(data.entry_id),
    node_id: string(data.node_id),
    protocols: list(data.protocols, protocol),
    public_address: string(data.public_address),
    public_host: optional(data.public_host),
    public_port: number(data.public_port),
    target_address: string(data.target_address),
    target_port: number(data.target_port),
    state: string(data.state),
    config_version: number(data.config_version),
    created_at: string(data.created_at),
    updated_at: string(data.updated_at),
    expires_at: optional(data.expires_at),
    error_message: optional(data.error_message),
  };
}

export function updateFrom(value: unknown): ClientUpdate {
  const data = fields(value ?? {});
  const state = member<ClientUpdate["state"]>(data.state || "idle", [
    "idle",
    "checking",
    "current",
    "available",
    "downloading",
    "ready",
    "error",
  ]);
  const progress = number(data.progress);
  if (progress > 100) invalid();
  return {
    state,
    progress,
    releaseNotes: list(data.releaseNotes, string),
    currentVersion: string(data.currentVersion, ""),
    availableVersion: optional(data.availableVersion),
    message: string(data.message, ""),
    ready: state === "ready" && flag(data.ready),
    mandatory: flag(data.mandatory),
  };
}

// Treat the pipe as a versioned boundary. Only copy fields the UI consumes.
// In particular, invitation results, peer keys and installer paths stay out of state.
export function snapshotFrom(value: unknown): ClientSnapshot {
  const data = fields(value);
  if (typeof data.authenticated !== "boolean") invalid();
  const state = member<ConnectionPhase>(data.state, [
    "connecting",
    "connected",
    "disconnecting",
    "disconnected",
    "error",
  ]);
  const quota = fields(data.portForwardQuota ?? {});
  const userId = optional(data.userId);
  const authenticated = data.authenticated;
  return {
    authenticated,
    state,
    authRestorePending: flag(data.authRestorePending),
    serviceUnavailable:
      flag(data.serviceUnavailable) ||
      string(data.message, "").startsWith("后台服务暂时不可达"),
    cleanupPending: flag(data.cleanupPending),
    connectionError: optional(data.connectionError),
    connectionWarning: optional(data.connectionWarning),
    connectionWaitingCleanup:
      state === "connecting" && flag(data.connectionWaitingCleanup),
    userId: authenticated ? userId : null,
    username: authenticated ? optional(data.username) : null,
    role: authenticated ? optional(data.role) : null,
    deviceId: authenticated ? optional(data.deviceId) : null,
    message: string(data.message, ""),
    tunnelMode: optional(data.tunnelMode),
    ipv4: optional(data.ipv4),
    ipv6: optional(data.ipv6),
    clientUpdate: updateFrom(data.clientUpdate),
    nodes: authenticated ? list(data.nodes, node) : [],
    nodeSelection: data.nodeSelection === "manual" ? "manual" : "auto",
    selectedNodeId: optional(data.selectedNodeId),
    selectedNodeName: optional(data.selectedNodeName),
    nodeRateLimit: limit(data.nodeRateLimit),
    trafficStats: authenticated ? traffic(data.trafficStats) : null,
    allowIpv4Global: flag(data.allowIpv4Global),
    allowIpv6Global: flag(data.allowIpv6Global),
    allowIpv4Split: flag(data.allowIpv4Split),
    allowIpv6Split: flag(data.allowIpv6Split),
    ipv4Mode: mode(data.ipv4Mode),
    ipv6Mode: mode(data.ipv6Mode),
    allowedIps: list(data.allowedIps, string),
    splitRouteSource: optional(data.splitRouteSource),
    splitRouteVersion: optional(data.splitRouteVersion),
    splitRouteSnapshot: optional(data.splitRouteSnapshot),
    splitIpv4PrefixCount: number(data.splitIpv4PrefixCount),
    splitIpv6PrefixCount: number(data.splitIpv6PrefixCount),
    splitRouteInstallMs: number(data.splitRouteInstallMs),
    nodeDnsServers: list(data.nodeDnsServers, string),
    dnsServers: list(data.dnsServers, string),
    dnsSplitEnabled: flag(data.dnsSplitEnabled),
    p2pEnabled: flag(data.p2pEnabled, true),
    p2pMessage: string(data.p2pMessage, ""),
    p2pPeers: authenticated ? list(data.p2pPeers, peer) : [],
    portForwardQuota: {
      ...(authenticated && quota.allowedTargetPorts != null
        ? { allowedTargetPorts: list(quota.allowedTargetPorts, number) }
        : {}),
      enabled: authenticated && flag(quota.enabled),
      limit: number(quota.limit),
      used: number(quota.used),
      available: number(quota.available),
    },
    portForwardEntries: authenticated
      ? list(data.portForwardEntries, forwardEntry)
      : [],
    portForwards: authenticated
      ? list(data.portForwards, forward).filter(
          (item) => !userId || item.user_id === userId,
        )
      : [],
    portForwardMessage: string(data.portForwardMessage, ""),
    portForwardFirewallWarning: authenticated
      ? string(data.portForwardFirewallWarning, "")
      : "",
    diagnosticUploadState: string(data.diagnosticUploadState, "idle"),
    diagnosticUploadMessage: authenticated
      ? string(data.diagnosticUploadMessage, "")
      : "",
    diagnosticUploadId: authenticated
      ? optional(data.diagnosticUploadId)
      : null,
  };
}
