import assert from "node:assert/strict";
import test from "node:test";
import { createClientState } from "../../src/composables/clientState.ts";
import { snapshotFrom } from "../../src/ipc/snapshot.ts";

const value = (fields = {}) =>
  snapshotFrom({
    authenticated: true,
    userId: "u1",
    state: "disconnected",
    username: "user",
    nodes: [{ nodeId: "node", entryId: "entry", healthy: true, name: "入口" }],
    ...fields,
  });
const online = (fields = {}) =>
  value({
    state: "connected",
    tunnelMode: "wireguard",
    deviceId: "current",
    ...fields,
  });
const waiting = () =>
  value({
    state: "connecting",
    connectionWaitingCleanup: true,
    message: "等待清理",
  });
const lease = {
  forward_id: "existing",
  entry_id: "public",
  node_id: "node",
  state: "active",
  public_address: "192.0.2.1",
  public_port: 20338,
  target_address: "192.0.2.2",
  target_port: 80,
  protocols: ["tcp"],
  user_id: "u1",
  username: "user",
  device_id: "current",
  created_at: "",
  updated_at: "",
};
const quota = { enabled: true, limit: 5, used: 1, available: 4 };

async function setup(initial = value()) {
  const calls = [];
  const handlers = {};
  const dispatch = async (cmd, args) => {
    calls.push(cmd);
    return handlers[cmd] ? handlers[cmd](args) : initial;
  };
  const app = createClientState({
    snapshot: dispatch,
    signal: dispatch,
    invitation: (r) => dispatch("invitation_request", r),
  });
  await app.refresh();
  calls.length = 0;
  return { app, calls, handlers };
}
function delayed() {
  let deliver;
  const promise = new Promise((resolve) => {
    deliver = resolve;
  });
  return { promise, deliver };
}

test("coalesces overlapping reads and rejects stale results across a write", async () => {
  const { app, handlers, calls } = await setup();
  const old = delayed();
  handlers.get_status = () => old.promise;
  handlers.set_p2p = () => value({ p2pEnabled: false });
  const pending = app.refresh();
  await app.refresh();
  await app.setP2p(false);
  old.deliver(value());
  await pending;
  assert.equal(app.status.value.p2pEnabled, false);
  assert.deepEqual(calls, ["get_status", "set_p2p"]);
});
test("connection owns the result, cancels once and discards late cleanup progress", async () => {
  const { app, calls, handlers } = await setup();
  const final = delayed();
  const late = delayed();
  handlers.connect = () => final.promise;
  const connect = app.toggleConnection();
  await app.toggleConnection();
  handlers.get_status = waiting;
  await app.refresh();
  assert.equal(app.canCancel.value, true);
  await Promise.all([app.cancelConnection(), app.cancelConnection()]);
  handlers.get_status = () => late.promise;
  const progress = app.refresh();
  final.deliver(value({ message: "已取消连接" }));
  assert.equal(await connect, true);
  late.deliver(waiting());
  await progress;
  assert.equal(app.connectionLabel.value, "未连接");
  assert.equal(app.notice.value, null);
  assert.deepEqual(calls, [
    "connect",
    "get_status",
    "cancel_connect",
    "get_status",
  ]);
});
test("tray operations lock controls and expose cleanup cancellation", async () => {
  const { app, calls, handlers } = await setup(waiting());
  await app.toggleConnection();
  await app.selectNode("entry");
  await app.setP2p(false);
  handlers.cancel_connect = () => {
    throw new Error("取消失败");
  };
  await app.cancelConnection();
  assert.equal(app.cancellationPending.value, false);
  assert.equal(app.canCancel.value, true);
  assert.deepEqual(calls, ["cancel_connect"]);
  handlers.get_status = online;
  await app.refresh();
  assert.equal(app.connected.value, true);
  assert.equal(app.canCancel.value, false);
});
test("loss of service preserves the last snapshot and disables mutations", async () => {
  const { app, handlers, calls } = await setup(online());
  for (const unavailable of [
    { serviceUnavailable: true },
    { message: "后台服务暂时不可达，当前显示上次已知状态" },
  ]) {
    handlers.get_status = () => value(unavailable);
    await app.refresh();
    assert.equal(app.connectionLabel.value, "状态未知");
    assert.equal(app.status.value.deviceId, "current");
    await app.toggleConnection();
    await app.logout();
    assert.equal(app.busy.value, true);
  }
  assert.deepEqual(calls, ["get_status", "get_status"]);
  handlers.get_status = () => value({ message: "连接已被服务端撤销" });
  await app.refresh();
  assert.equal(app.busy.value, false);
  assert.equal(app.connected.value, false);
  assert.match(app.notice.value.text, /撤销/);
});
test("unmounted sessions reject late login, progress and future work", async () => {
  const { app, handlers, calls } = await setup(value({ authenticated: false }));
  const delayedLogin = delayed();
  handlers.login = () => delayedLogin.promise;
  const login = app.login("user", crypto.randomUUID());
  app.dispose();
  delayedLogin.deliver(value());
  assert.equal(await login, false);
  await app.tick(false);
  assert.equal(app.status.value.authenticated, false);
  assert.deepEqual(calls, ["login"]);
});
test("failed select and rejected modes preserve state", async () => {
  const { app, handlers, calls } = await setup(value({ allowIpv4Split: true }));
  await app.setMode("ipv4", "global");
  await app.setMode("ipv6", "split");
  handlers.set_traffic_mode = () =>
    value({ state: "error", message: "权限已撤销" });
  assert.equal(await app.setMode("ipv4", "split"), false);
  assert.equal(app.status.value.ipv4Mode, "internal");
  assert.equal(app.connectionLabel.value, "未连接");
  handlers.select_node = () => {
    throw new Error("节点暂不可用");
  };
  await app.selectNode("node");
  assert.equal(await app.selectNode("entry"), false);
  assert.deepEqual(calls, ["set_traffic_mode", "select_node"]);
  assert.equal(app.busy.value, false);
});
test("diagnostic upload failure cannot report an old success", async () => {
  const { app, handlers } = await setup(
    online({
      diagnosticUploadState: "uploaded",
      diagnosticUploadMessage: "old success",
    }),
  );
  handlers.upload_diagnostics = () =>
    online({
      diagnosticUploadState: "error",
      diagnosticUploadMessage: "请求频繁",
    });
  assert.equal(await app.uploadDiagnostics(), false);
  assert.equal(app.notice.value.text, "请求频繁");
  assert.equal(app.connected.value, true);
  assert.equal(app.busy.value, false);
});
test("forward creation verifies the newly submitted lease and preserves firewall warnings", async () => {
  const s = online({ portForwardQuota: quota, portForwards: [lease] });
  const { app, calls, handlers } = await setup(s);
  const create = () => app.createForward("public", ["tcp"], 443);
  assert.equal(await create(), false);
  handlers.create_port_forward = handlers.list_port_forward_quota = () =>
    online({
      portForwardQuota: { ...quota, used: 2, available: 3 },
      portForwards: [
        lease,
        { ...lease, forward_id: "second", target_port: 443 },
      ],
      portForwardFirewallWarning: "请检查防火墙",
    });
  assert.equal(await create(), true);
  assert.equal(app.notice.value, null);
  assert.equal(app.status.value.portForwardFirewallWarning, "请检查防火墙");
  assert.equal(app.connected.value, true);
  assert.equal(calls.filter((c) => c === "list_port_forward_quota").length, 2);
});
test("a failed refresh preserves existing data without erasing the failure on later requests", async () => {
  const { app, handlers, calls } = await setup(
    online({ portForwardQuota: quota, portForwards: [lease] }),
  );
  handlers.list_port_forward_entries = () => {
    throw new Error("无法读取入口");
  };
  await app.refreshForwards();
  assert.deepEqual(calls, [
    "list_port_forward_quota",
    "list_port_forward_entries",
    "list_port_forwards",
  ]);
  assert.match(app.forwardingError.value, /无法读取入口/);
  assert.equal(app.status.value.portForwards.length, 1);
  assert.equal(app.busy.value, false);
});
test("a quota-only sync never clears entry or lease failures and full recovery clears each independently", async () => {
  const { app, handlers } = await setup(
    online({ portForwardQuota: quota, portForwards: [lease] }),
  );
  handlers.list_port_forward_entries = () => {
    throw new Error("入口暂不可用");
  };
  handlers.list_port_forwards = () => {
    throw new Error("列表暂不可用");
  };
  await app.refreshForwards();
  handlers.release_port_forward = () => online({ portForwards: [] });
  handlers.list_port_forward_quota = () => online({ portForwards: [] });
  assert.ok(await app.releaseForward(lease.forward_id));
  assert.match(app.forwardingError.value, /入口暂不可用/);
  assert.match(app.forwardingError.value, /列表暂不可用/);
  handlers.list_port_forward_quota = () => {
    throw new Error("额度暂不可用");
  };
  await app.refreshForwards(true);
  assert.match(app.forwardingError.value, /额度暂不可用/);
  delete handlers.list_port_forward_quota;
  delete handlers.list_port_forward_entries;
  await app.refreshForwards(true);
  assert.doesNotMatch(app.forwardingError.value, /额度暂不可用/);
  assert.match(app.forwardingError.value, /入口暂不可用/);
  await app.refreshForwards();
  assert.equal(app.forwardingError.value, "列表暂不可用");
  delete handlers.list_port_forwards;
  await app.refreshForwards();
  assert.equal(app.forwardingError.value, "");
});
test("forward failures and pending hydration remain scoped to their account", async () => {
  const { app, handlers, calls } = await setup(
    value({ clientUpdate: { state: "current" } }),
  );
  handlers.list_port_forward_entries = () => {
    throw new Error("旧账号读取失败");
  };
  await app.refreshForwards();
  assert.ok(app.forwardingError.value);
  const next = value({
    userId: "u2",
    username: "next",
    clientUpdate: { state: "current" },
  });
  handlers.get_status =
    handlers.list_port_forward_quota =
    handlers.list_port_forward_entries =
    handlers.list_port_forwards =
      () => next;
  await app.refresh();
  await app.refreshForwards(true);
  assert.equal(app.forwardingError.value, "");
  calls.length = 0;
  await app.tick(false);
  assert.deepEqual(calls, [
    "list_port_forward_quota",
    "list_port_forward_entries",
    "list_port_forwards",
  ]);
});
test("invitation errors stay local and registration is never retried", async () => {
  const { app, handlers, calls } = await setup();
  handlers.invitation_request = () => {
    throw new Error("无法确认注册结果");
  };
  await assert.rejects(
    app.invitationRequest({
      operation: "register",
      code: crypto.randomUUID(),
      password: crypto.randomUUID(),
      username: "u",
    }),
  );
  assert.deepEqual(calls, ["invitation_request"]);
  assert.equal(app.notice.value, null);
  assert.equal(app.busy.value, false);
});
test("mandatory updates block new connections only and never interrupt an active tunnel", async () => {
  const update = {
    state: "ready",
    ready: true,
    mandatory: true,
    availableVersion: "next",
  };
  const { app, calls, handlers } = await setup(
    online({ clientUpdate: update }),
  );
  await app.installUpdate();
  assert.equal(app.canConnect.value, true);
  handlers.disconnect = () => value({ clientUpdate: update });
  await app.toggleConnection();
  assert.equal(app.canConnect.value, false);
  await app.toggleConnection();
  await app.installUpdate();
  assert.deepEqual(calls, ["disconnect", "install_update"]);
});
test("status, forward hydration and node probes share a deterministic scheduler", async (t) => {
  let now = 1_000_000;
  t.mock.method(Date, "now", () => now);
  const { app, calls } = await setup(
    value({ clientUpdate: { state: "current" } }),
  );
  await app.tick(false);
  assert.deepEqual(calls, [
    "list_port_forward_quota",
    "list_port_forward_entries",
    "list_port_forwards",
  ]);
  calls.length = 0;
  for (let i = 0; i < 15; i++) {
    now += 1000;
    await app.tick(false);
  }
  assert.deepEqual(calls, [
    "get_status",
    "get_status",
    "get_status",
    "list_nodes",
  ]);
  now += 15_000;
  await app.tick(false, false);
  assert.equal(calls.length, 4);
});
test("failed update checks back off without replacing client state", async (t) => {
  let now = 1_000_000;
  t.mock.method(Date, "now", () => now);
  const { app, calls, handlers } = await setup(online());
  handlers.check_update = () =>
    value({ clientUpdate: { state: "error", message: "超时" } });
  await app.tick(false);
  assert.equal(app.connected.value, true);
  assert.equal(app.notice.value, null);
  now += 29_000;
  await app.tick(false);
  assert.equal(calls.filter((c) => c === "check_update").length, 1);
  now += 1_000;
  await app.tick(false);
  assert.equal(calls.filter((c) => c === "check_update").length, 2);
});

test("a successful node refresh cannot replace a connection failure with a success alert", async () => {
  const { app, handlers } = await setup(
    value({ state: "error", message: "节点未完成握手" }),
  );
  assert.equal(app.lastError.value, "节点未完成握手");
  handlers.list_nodes = () =>
    value({ state: "error", message: "节点列表和账户授权已刷新" });
  await app.refreshNodes(true);
  assert.equal(app.lastError.value, "节点未完成握手");
  assert.equal(app.notice.value.text, "节点未完成握手");
  handlers.get_status = () =>
    value({
      state: "error",
      message: "权限已更新",
      connectionError: "隧道清理失败",
    });
  await app.refresh();
  assert.equal(app.lastError.value, "隧道清理失败");
});
test("a pending cleanup is recoverable before login and before a mandatory update", async () => {
  for (const authenticated of [false, true]) {
    const { app, calls, handlers } = await setup(
      value({
        authenticated,
        state: "error",
        cleanupPending: true,
        clientUpdate: { state: "available", mandatory: true },
        connectionError: "清理未完成",
      }),
    );
    assert.equal(app.canConnect.value, true);
    await app.tick(true);
    assert.deepEqual(calls, []);
    handlers.disconnect = () => value({ authenticated });
    await app.toggleConnection();
    assert.deepEqual(calls, ["disconnect"]);
    assert.equal(app.status.value.cleanupPending, false);
    assert.equal(app.notice.value.kind, "info");
  }
});
test("remote loss or queued cleanup gives a warning, with typed and legacy messages", async () => {
  for (const warning of [
    "主控长时间不可达，设备授权已过期并断开",
    "本机已断开，主控已受理撤销，仍在等待节点确认",
    "旧设备正在清理",
  ]) {
    const { app, handlers } = await setup(online());
    handlers.get_status = () =>
      value({
        message: warning,
        connectionWarning: warning.startsWith("旧") ? warning : null,
      });
    await app.refresh();
    assert.deepEqual(
      { ...app.notice.value },
      { kind: "warning", text: warning },
    );
  }
});

test("a submitted release remains visible until the node confirms it", async () => {
  const { app, handlers, calls } = await setup(
    online({ portForwardQuota: quota, portForwards: [lease] }),
  );
  const pending = online({
    portForwardQuota: quota,
    portForwards: [{ ...lease, state: "releasing" }],
  });
  handlers.release_port_forward = () => pending;
  handlers.list_port_forward_quota = () => pending;
  assert.equal(await app.releaseForward(lease.forward_id), true);
  assert.equal(app.status.value.portForwards[0].state, "releasing");
  assert.equal(app.status.value.portForwardQuota.used, 1);
  assert.equal(await app.releaseForward(lease.forward_id), false);
  assert.equal(calls.filter((c) => c === "release_port_forward").length, 1);
});
test("a restricted destination port never reaches the application bridge", async () => {
  const { app, calls } = await setup(
    online({ portForwardQuota: { ...quota, allowedTargetPorts: [80, 443] } }),
  );
  assert.equal(await app.createForward(null, ["tcp"], 5000), false);
  assert.deepEqual(calls, []);
});
