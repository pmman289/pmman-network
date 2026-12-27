import assert from "node:assert/strict";
import test from "node:test";
import { snapshotFrom, updateFrom } from "../../src/ipc/snapshot.ts";
import {
  bytes,
  displayAddress,
  elapsedTime,
  endpoint,
  forwardChoices,
  isConnected,
  latency,
  modesFor,
  nodeGroups,
  rateLimit,
  supports,
  validPort,
  validateNewPassword,
} from "../../src/utils/network.ts";
import {
  messageSummary,
  p2pSummary,
  redact,
  registrationNameError,
} from "../../src/utils/presentation.ts";

function snapshot(overrides = {}) {
  return snapshotFrom({
    authenticated: true,
    state: "disconnected",
    ...overrides,
  });
}
const entry = { nodeId: "east", name: "华东入口", healthy: true };

test("legacy snapshots get safe defaults without inventing measurements", () => {
  const s = snapshot({ nodes: [entry] });
  assert.equal(s.clientUpdate.state, "idle");
  assert.deepEqual(s.portForwards, []);
  assert.equal(s.nodes[0].physicalNodeId, "east");
  assert.equal(s.nodes[0].entryId, "east");
  assert.equal(s.nodes[0].probeMode, "udp");
  assert.equal(latency(s.nodes[0]), "待探测");
  assert.equal(rateLimit(s.nodes[0].rateLimit), "未提供限速信息");
  assert.equal(s.trafficStats, null);
});
test("malformed states, permissions, percentages and unsupported probes fail closed", () => {
  for (const bad of [
    null,
    {},
    { authenticated: true },
    { state: "connected", authenticated: "true" },
    { state: "connected", authenticated: true, allowIpv4Global: "true" },
    {
      state: "disconnected",
      authenticated: true,
      nodes: [{ ...entry, probeMode: "tcp" }],
    },
    {
      state: "disconnected",
      authenticated: true,
      clientUpdate: { state: "ready", progress: 101 },
    },
    { state: "disconnected", authenticated: true, allowedIps: [{}] },
  ])
    assert.throws(() => snapshotFrom(bad), /状态格式/);
  assert.equal(updateFrom({ state: "error", ready: true }).ready, false);
});
test("only the current authenticated WireGuard state can claim connectivity", () => {
  assert.equal(isConnected(snapshot({ state: "connected" })), false);
  assert.equal(
    isConnected(snapshot({ state: "connecting", tunnelMode: "wireguard" })),
    false,
  );
  assert.equal(
    isConnected(
      snapshot({
        authenticated: false,
        state: "connected",
        tunnelMode: "wireguard",
      }),
    ),
    false,
  );
  assert.equal(
    isConnected(snapshot({ state: "connected", tunnelMode: "wireguard" })),
    true,
  );
});
test("IPC allowlist drops one-time results, peer material, paths and other users' leases", () => {
  const discarded = crypto.randomUUID();
  const s = snapshot({
    userId: "viewer",
    invitationResult: { code: discarded },
    clientUpdate: { installerPath: discarded, sha256: discarded },
    p2pPeers: [
      {
        username: "online",
        deviceId: "second",
        publicKey: discarded,
        directEndpoint: discarded,
        ipv4: "",
        ipv6: "",
        path: "idle",
      },
    ],
    portForwards: [
      {
        user_id: "other",
        username: "other",
        forward_id: "former",
        entry_id: "test",
        node_id: "test",
        public_address: "",
        target_address: "",
        state: "active",
        updated_at: "",
        created_at: "",
        device_id: discarded,
      },
    ],
  });
  assert.equal(JSON.stringify(s).includes(discarded), false);
  assert.equal(s.portForwards.length, 0);
});
test("node groups honor probe results, configured tie breaks and entry identity", () => {
  const { nodes } = snapshot({
    nodes: [
      { ...entry, entryId: "slow", region: "华东", latencyMs: 42 },
      { ...entry, entryId: "fast", region: "华东", latencyMs: 7, sortOrder: 6 },
      {
        ...entry,
        entryId: "preferred",
        region: "华东",
        latencyMs: 7,
        sortOrder: -3,
        probeMode: "icmp",
      },
      { ...entry, entryId: "unmeasured", region: "华东" },
      {
        ...entry,
        entryId: "retired",
        region: "华东",
        healthy: false,
        latencyMs: 1,
      },
    ],
  });
  assert.deepEqual(
    nodeGroups(nodes, "华东")[0].entries.map((n) => n.entryId),
    ["preferred", "fast", "slow", "unmeasured", "retired"],
  );
  assert.equal(nodeGroups(nodes, "PREFERRED")[0].entries[0].probeMode, "icmp");
  const order = new Map([
    ["slow", 0],
    ["fast", 1],
  ]);
  const updated = nodes.map((node) =>
    node.entryId === "slow" ? { ...node, latencyMs: 188 } : node,
  );
  const held = nodeGroups(updated, "", order)[0].entries;
  assert.equal(held[0].entryId, "slow");
  assert.equal(held[0].latencyMs, 188);
  assert.equal(nodeGroups(updated, "")[0].entries[0].entryId, "preferred");
  assert.equal(nodeGroups(nodes, "无匹配").length, 0);
  assert.equal(nodes[0].entryId, "slow");
});
test("automatic forwarding compares physical RTT and only available protocol pools", () => {
  const { nodes } = snapshot({
    nodes: [
      { ...entry, entryId: "slow-path", latencyMs: 110 },
      { ...entry, entryId: "fast-path", latencyMs: 18 },
      { ...entry, nodeId: "west", latencyMs: 42 },
      { ...entry, nodeId: "blocked", latencyMs: 1, healthy: false },
    ],
  });
  const pool = (node_id, extra = {}) => ({
    entry_id: node_id + "-public",
    node_id,
    name: node_id,
    available_ports: 1,
    node_healthy: true,
    enabled: true,
    protocols: ["tcp", "udp"],
    ...extra,
  });
  const choices = forwardChoices(nodes, [
    pool("west"),
    pool("east", { protocols: ["tcp"] }),
    pool("blocked"),
    pool("idle", { node_healthy: false }),
    pool("disabled", { enabled: false }),
    pool("full", { available_ports: 0 }),
  ]);
  assert.deepEqual(
    choices.map((c) => c.entry_id),
    ["east-public", "west-public", "blocked-public"],
  );
  assert.equal(choices[0].latencyMs, 18);
  assert.equal(choices[2].latencyMs, null);
  assert.equal(
    choices.find((entry) => supports(entry, ["udp", "tcp"])).entry_id,
    "west-public",
  );
  assert.equal(supports(choices[0], []), false);
});
test("authorized modes remain independent across the address families", () => {
  const s = snapshot({ allowIpv4Split: true, allowIpv6Global: true });
  assert.deepEqual(modesFor(s, "ipv4"), ["internal", "split"]);
  assert.deepEqual(modesFor(s, "ipv6"), ["internal", "global"]);
});
test("dual stack endpoints preserve legal address notation", () => {
  assert.equal(displayAddress("2001:db8::1/128"), "2001:db8::1");
  assert.equal(endpoint("2001:db8::1/128", 65535), "[2001:db8::1]:65535");
  assert.equal(endpoint("[::1]", 1), "[::1]:1");
  assert.equal(endpoint("192.0.2.8/32", 1), "192.0.2.8:1");
  assert.equal(endpoint("host.example", 80), "host.example:80");
  for (const bad of [0, -1, 65536, 1.2, NaN, Infinity, null, undefined, "1"])
    assert.equal(validPort(bad), false);
  assert.equal(validPort(1) && validPort(65535), true);
});
test("client password validation follows the master's UTF-8 byte bounds", () => {
  const sample = String.fromCodePoint(0x4e00);
  assert.equal(validateNewPassword(sample.repeat(2), sample.repeat(2)), "");
  assert.match(
    validateNewPassword(sample.repeat(86), sample.repeat(86)),
    /256/,
  );
  assert.match(validateNewPassword(sample.repeat(2), sample), /不一致/);
});
test("registration rejects dot path segments without banning names with dots", () => {
  for (const name of [".", "..", "", "a/b", "bad name", "a".repeat(65)])
    assert.ok(registrationNameError(name));
  for (const name of ["...", ".user", "a.b", "A-z_0", "a".repeat(64)])
    assert.equal(registrationNameError(name), "");
});
test("diagnostic redaction protects quoted and truncated multi-word values", () => {
  const marker = crypto.randomUUID();
  const secret = "first word, another \\" + '" ' + marker;
  const object = { password: secret, apiToken: secret, status: "ok" };
  const safe = JSON.parse(redact(JSON.stringify(object)));
  assert.equal(safe.status, "ok");
  assert.equal(safe.password, "[已隐藏]");
  assert.equal(safe.apiToken, "[已隐藏]");
  for (const text of [
    "private_key='first word, " + marker + "'",
    'secret="first word; ' + marker,
    'password="truncated ' + marker + "\\",
    "inviteCode=first word " + marker,
    "token=x password='first, " + marker + "'",
    "password='first\\' second " + marker + "'",
  ]) {
    assert.ok(!redact(text).includes(marker));
    assert.equal(redact(redact(text)), redact(text));
  }
});
test("diagnostics distinguish missing counters, elapsed time and P2P fallback", () => {
  assert.equal(elapsedTime(25 * 3_600_000 + 1000), "25:00:01");
  assert.equal(elapsedTime(-1), "00:00:00");
  assert.equal(bytes(1024), "1.0 KiB");
  assert.equal(rateLimit({ uploadMbps: 0, downloadMbps: 0 }), "不限速");
  assert.equal(p2pSummary("UPnP 映射失败", true, true), "直连已开启");
  assert.match(messageSummary("请求超时"), /超时/);
  const text = crypto.randomUUID();
  assert.ok(
    !redact(`Bearer ${text} token=${text} password=${text}`).includes(text),
  );
});

test("common registration and port restrictions keep their actionable summaries", () => {
  assert.match(messageSummary("主控 HTTP 409；用户名已存在"), /登录/);
  assert.match(messageSummary("主控 HTTP 400；邀请码不可用或已过期"), /邀请码/);
  assert.match(
    messageSummary("主控 HTTP 429；注册请求过于频繁"),
    /请求过于频繁/,
  );
  assert.match(
    messageSummary("主控 HTTP 403；请求的协议或目标端口未获授权"),
    /目标端口/,
  );
});
