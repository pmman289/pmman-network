// @ts-check
// Only synthetic identities, TEST-NET endpoints and documentation IPv6 addresses.
export const now = new Date("2026-12-16T14:36:20+08:00");
/** @param {number} seconds */
const ago = (seconds) => new Date(+now - seconds * 1000).toISOString();

/** @type {import("../../admin/src/types/index").Session} */
export const session = {
  username: "ops.admin",
  user_id: "demo-0",
  token: "fixture-only",
  role: "admin",
  expires_at: ago(-3600),
  must_change_password: false,
  allow_ipv4_global: true,
  allow_ipv6_global: true,
  allow_ipv4_split: true,
  allow_ipv6_split: true,
};

/** @type {[string, string, string, number | null][]} */
const sites = [
  ["gz-01", "华南主站", "广州", 3],
  ["sh-01", "华东接入", "上海", 7],
  ["hk-02", "港岛中继", "香港", 12],
  ["cd-01", "西南备站", "成都", 960],
  ["bj-02", "华北接入", "北京", null],
  ["hz-01", "演示环境", "杭州", 86400],
];
/** @type {import("../../admin/src/types/index").Node[]} */
const nodes = sites.map(([nodeId, name, region, age], i) => ({
  nodeId,
  name,
  region,
  registered: age !== null,
  enabled: nodeId !== "hz-01",
  connectable: true,
  healthy: age !== null && age < 60,
  lastSeenAt: age === null ? "" : ago(age),
  wireguardEndpoint: age ? `192.0.2.${10 + i}:51820` : "",
  probeEndpoint: age ? `192.0.2.${10 + i}:51821` : "",
  serverPublicKey: "",
  wireguardInterface: age ? "wg-demo" : null,
  routeTable: age ? "100" : null,
  rateLimit: { uploadMbps: i === 1 ? 50 : 0, downloadMbps: i === 1 ? 200 : 0 },
  resourceVersion: age ? "0.3.5" : null,
  desiredResourceVersion: i === 3 ? "0.3.6" : null,
  network: {
    dns_servers: [],
    pmmandns_upstreams: [],
    pmmandns_domestic_upstreams: [],
    pmmandns_foreign_upstreams: [],
    pmmandns_domestic_rules: [],
    pmmandns_foreign_rules: [],
    pmmandns_default_group: "domestic",
    pmmandns_rules: [],
  },
}));

const accounts = [
  session.username,
  "studio.design",
  "ops.east",
  "guest.demo",
  "qa.mobile",
  "build.windows",
  "docs.editor",
  "release.ops",
  "support",
  "ui.preview",
  ...Array.from({ length: 14 }, (_, i) => `lab-${i + 10}`),
];
/** @param {number} i */
const ipv4 = (i) => `10.42.8.${i}`;
/** @param {number} i */
const ipv6 = (i) => `2001:db8:42::${i.toString(16)}`;
/** @param {number} i */
const active = (i) => i > 0 && i <= 18 && i !== 3 && i !== 6;

/** @type {import("../../admin/src/types/index").User[]} */
const users = accounts.map((username, i) => ({
  username,
  user_id: `demo-${i}`,
  role: i === 0 || i === 2 ? "admin" : "user",
  enabled: i !== 3,
  created_at: ago((90 - i * 3) * 86400 + i * 781),
  allow_ipv4_global: i % 2 === 0,
  allow_ipv6_global: i % 4 === 0,
  allow_ipv4_split: i % 3 !== 1,
  allow_ipv6_split: i % 3 !== 1,
  address_mode: i === 2 ? "fixed" : "automatic",
  reserved_ipv4: i === 2 ? ipv4(i) : null,
  reserved_ipv6: i === 2 ? ipv6(i) : null,
  leased_ipv4: active(i) ? ipv4(i) : null,
  leased_ipv6: active(i) ? ipv6(i) : null,
}));

/** @type {import("../../admin/src/types/index").Device[]} */
const devices = users.slice(1, 21).map(({ username, user_id }, index) => {
  const i = index + 1;
  return {
    username,
    user_id,
    device_id: `desktop-${i}`,
    public_key: "",
    node_id: nodes[index % 3].nodeId,
    ipv4: ipv4(i),
    ipv6: ipv6(i),
    ipv4_mode: "internal",
    ipv6_mode: "internal",
    status: active(i) ? "active" : i === 3 ? "revoked" : "released",
    config_version: 4,
    last_seen_at: ago(i * (i > 18 ? 3600 : 2)),
    traffic: {
      nodeTxBytes: 0,
      nodeRxBytes: 0,
      p2pDirectTxBytes: 0,
      p2pDirectRxBytes: 0,
      p2pRelayTxBytes: 0,
      p2pRelayRxBytes: 0,
    },
  };
});

/** @type {import("../../admin/src/api/addressPools").PoolList} */
const pools = {
  revision: 3,
  ipv4_pool_id: "office",
  ipv6_pool_id: "office",
  pools: [
    {
      pool_id: "office",
      name: "协作网络",
      description: "双栈办公终端",
      segments: ["10.42.8.0/27", "2001:db8:42::/122"],
      exclusions: [],
      warnings: [],
      ipv4: {
        capacity: "30",
        allocated: "17",
        releasing: "1",
        available: "13",
      },
      ipv6: {
        capacity: "63",
        allocated: "17",
        releasing: "1",
        available: "46",
      },
    },
  ],
};

/** @type {import("../../admin/src/api/resources").Metrics} */
const metrics = {
  uptime_seconds: 975340,
  requests_total: 183462,
  requests_in_flight: 2,
  responses_4xx: 87,
  responses_5xx: 2,
  rate_limited_total: 3,
  latency_ms_total: 1174157,
  database_schema_version: 8,
  database_healthy: true,
};

/** @type {import("../../admin/src/types/index").ClientRelease[]} */
const releases = [
  "优化网络切换后的自动重连",
  "支持按地址族设置分流策略",
  "修复休眠恢复后的节点状态显示",
  "改善高分辨率屏幕下的文本清晰度",
].map((note, i) => ({
  product: "Pmman Network",
  channel: "stable",
  platform: "windows",
  arch: "x64",
  version: `0.3.${6 - i}`,
  minSupportedVersion: "0.3.0",
  mandatoryAfter: i === 0 ? ago(-86400 * 7) : null,
  installerFile: `demo-0.3.${6 - i}-update.exe`,
  size: 14582940 - i * 189120,
  sha256: String(i + 1).repeat(64),
  signature: "",
  publishedAt: ago((1 + i * 8) * 86400),
  releaseNotes: [note],
  active: i === 0,
}));

export const resources = {
  "/v1/admin/users": users,
  "/v1/admin/nodes": nodes,
  "/v1/admin/devices": devices,
  "/v1/admin/metrics": metrics,
  "/v1/admin/address-pools": pools,
  "/v1/admin/client-releases/stable": releases,
};

// A secondary pool must not mask exhaustion of the primary IPv4 pool.
const full = {
  ...pools.pools[0],
  ipv4: { capacity: "30", allocated: "30", releasing: "0", available: "0" },
  ipv6: {
    capacity: "18446744073709551614",
    allocated: "17",
    releasing: "0",
    available: "18446744073709551597",
  },
};
const spare = {
  ...pools.pools[0],
  name: "备用网络",
  pool_id: "backup",
  segments: ["10.43.0.0/20"],
  ipv4: { capacity: "4094", allocated: "0", releasing: "0", available: "4094" },
  ipv6: { capacity: "0", allocated: "0", releasing: "0", available: "0" },
};
export const scarce = {
  ...resources,
  "/v1/admin/address-pools": { ...pools, pools: [full, spare] },
};
/** @type {Omit<typeof resources, "/v1/admin/client-releases/stable">} */
export const empty = {
  "/v1/admin/users": users.slice(0, 1),
  "/v1/admin/nodes": [],
  "/v1/admin/devices": [],
  "/v1/admin/address-pools": {
    ...pools,
    ipv4_pool_id: "",
    ipv6_pool_id: "",
    pools: [],
  },
  "/v1/admin/metrics": {
    ...metrics,
    uptime_seconds: 32,
    requests_total: 0,
    responses_4xx: 0,
    responses_5xx: 0,
    rate_limited_total: 0,
    latency_ms_total: 0,
  },
};
