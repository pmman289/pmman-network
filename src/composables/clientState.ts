import { computed, ref, shallowRef } from "vue";
import { snapshotFrom } from "../ipc/snapshot.ts";
import type {
  ClientBridge,
  Operation,
  Params,
  SnapshotCommand,
} from "../ipc/bridge.ts";
import type {
  AddressFamily,
  ClientSnapshot,
  Notice,
  PortForwardProtocol,
  TrafficMode,
} from "../types/client.ts";
import type { InvitationRequest } from "../../shared/invitations.ts";
import {
  elapsedTime,
  isConnected,
  modesFor,
  validPort,
} from "../utils/network.ts";
import { errorText, redact } from "../utils/presentation.ts";

type Mutation = Exclude<SnapshotCommand, "get_status">;
type Check = (value: ClientSnapshot) => boolean;
const forwardReads = [
  "list_port_forward_quota",
  "list_port_forward_entries",
  "list_port_forwards",
] as const;

export function createClientState(bridge: ClientBridge) {
  // A snapshot is immutable until the next IPC result. Avoid reactive proxies
  // for large lists of split prefixes, peers and allocations.
  const status = shallowRef(
    snapshotFrom({ state: "disconnected", authenticated: false }),
  );
  const operation = ref<Operation | null>(null);
  const starting = ref(true);
  const syncing = ref(false);
  const unavailable = ref("");
  const notice = ref<Notice | null>(null);
  const forwardingError = ref("");
  const forwardErrors = new Map<(typeof forwardReads)[number], string>();
  const lastError = ref("");
  const updateError = ref("");
  const cancellationPending = ref(false);
  const lastUpdated = ref<Date | null>(null);
  const observedSince = ref<number | null>(null);
  const now = ref(Date.now());
  const connected = computed(() => isConnected(status.value));
  const connecting = computed(
    () => operation.value === "connect" || status.value.state === "connecting",
  );
  const disconnecting = computed(
    () =>
      operation.value === "disconnect" ||
      operation.value === "logout" ||
      status.value.state === "disconnecting",
  );
  const busy = computed(() =>
    Boolean(
      starting.value ||
      unavailable.value ||
      operation.value ||
      connecting.value ||
      disconnecting.value,
    ),
  );
  const locked = computed(
    () => busy.value || connected.value || Boolean(status.value.cleanupPending),
  );
  const automatic = computed(() => status.value.nodeSelection !== "manual");
  const selectedNode = computed(() =>
    status.value.nodes.find(
      (node) => node.entryId === status.value.selectedNodeId,
    ),
  );
  const availableNodes = computed(() =>
    status.value.nodes.filter((node) => node.healthy),
  );
  const canConnect = computed(
    () =>
      !busy.value &&
      (status.value.cleanupPending ||
        connected.value ||
        (status.value.authenticated &&
          !status.value.clientUpdate.mandatory &&
          (automatic.value
            ? availableNodes.value.length > 0
            : Boolean(selectedNode.value?.healthy)))),
  );
  const canCancel = computed(
    () =>
      connecting.value &&
      status.value.connectionWaitingCleanup &&
      !unavailable.value,
  );
  const elapsed = computed(() =>
    observedSince.value === null
      ? "—"
      : elapsedTime(now.value - observedSince.value),
  );
  const nodeLabel = computed(() =>
    !connected.value && automatic.value
      ? "自动选择"
      : selectedNode.value?.name ||
        status.value.selectedNodeName ||
        "入口不可用",
  );
  const connectionLabel = computed(() =>
    unavailable.value
      ? "状态未知"
      : status.value.cleanupPending
        ? "清理未完成"
        : connecting.value
          ? "正在连接"
          : disconnecting.value
            ? "正在断开"
            : connected.value
              ? "已连接"
              : status.value.state === "error"
                ? "连接失败"
                : "未连接",
  );
  let disposed = false;
  let revision = 0;
  let lastReported = "";
  let nextProbe = 0;
  let nextForwards = Infinity;
  let hydrate = false;
  let nextRead = 0;
  let nextUpdate = 0;
  let backoff = 30_000;

  function fail(text: string) {
    lastError.value = redact(text);
    notice.value = { kind: "error", text: lastError.value };
  }

  function apply(snapshot: ClientSnapshot, source: SnapshotCommand) {
    if (snapshot.serviceUnavailable) {
      unavailable.value = snapshot.message || "无法联系后台服务";
      return;
    }
    const previous = status.value;
    const changedUser =
      previous.authenticated !== snapshot.authenticated ||
      (snapshot.userId ?? snapshot.username) !==
        (previous.userId ?? previous.username);
    if (changedUser) {
      lastReported = "";
      forwardErrors.clear();
      forwardingError.value = "";
      lastError.value = "";
      notice.value = null;
      hydrate = snapshot.authenticated;
      nextProbe = Date.now() + 15_000;
      nextForwards = Infinity;
      cancellationPending.value = false;
    }
    // Only status or update commands observe the live update worker.
    if (
      source !== "get_status" &&
      source !== "check_update" &&
      source !== "download_update"
    ) {
      snapshot = { ...snapshot, clientUpdate: previous.clientUpdate };
    }
    if (isConnected(snapshot)) {
      if (
        !isConnected(previous) ||
        previous.deviceId !== snapshot.deviceId ||
        changedUser
      ) {
        observedSince.value = Date.now();
        now.value = observedSince.value;
      }
    } else {
      observedSince.value = null;
    }
    if (snapshot.state !== "connecting") cancellationPending.value = false;
    // A successful list refresh can coexist with an earlier tunnel failure.
    // Do not promote unrelated response text to a connection error.
    if (snapshot.state === "error") {
      const entered =
        previous.state !== "error" ||
        changedUser ||
        !!snapshot.cleanupPending !== !!previous.cleanupPending;
      const problem =
        snapshot.connectionError ||
        (entered || source === "connect" || source === "disconnect"
          ? snapshot.message
          : "");
      if (problem && lastReported !== problem) {
        fail(problem);
        lastReported = problem;
      }
    } else {
      if (previous.cleanupPending && !snapshot.cleanupPending) {
        notice.value = { kind: "info", text: "本机隧道与路由已清理。" };
      }
      lastReported = "";
      const warning =
        snapshot.connectionWarning ||
        (/已被.*撤销|登录.*失效|无法保存登录状态|清理未完全成功|授权已过期并断开|等待节点确认|节点列表读取失败|本机登录状态不可用/.test(
          snapshot.message,
        )
          ? snapshot.message
          : "");
      if (
        warning &&
        warning !== (previous.connectionWarning || previous.message)
      ) {
        notice.value = { kind: "warning", text: redact(warning) };
      }
    }
    status.value = snapshot;
    unavailable.value = "";
    lastUpdated.value = new Date();
    starting.value = snapshot.authRestorePending;
    const state = snapshot.clientUpdate.state;
    if (state === "error" && nextUpdate === Infinity) {
      nextUpdate = Date.now() + backoff;
      backoff = Math.min(backoff * 2, 30 * 60_000);
    } else if (["current", "available", "ready"].includes(state)) {
      backoff = 30_000;
      nextUpdate = Infinity;
    }
  }

  async function refresh() {
    if (
      disposed ||
      syncing.value ||
      (operation.value && operation.value !== "connect")
    )
      return;
    syncing.value = true;
    const at = revision;
    const started = Date.now();
    try {
      const snapshot = await bridge.snapshot("get_status");
      if (disposed || at !== revision) return;
      if (snapshot.serviceUnavailable)
        throw new Error(snapshot.message || "无法联系后台服务");
      if (operation.value !== "connect" || snapshot.state === "connecting")
        apply(snapshot, "get_status");
      else unavailable.value = "";
    } catch (error) {
      if (!disposed && at === revision) unavailable.value = errorText(error);
    } finally {
      if (!disposed) {
        syncing.value = false;
        const update = status.value.clientUpdate.state;
        if (at === revision)
          nextRead =
            started +
            (connecting.value ||
            disconnecting.value ||
            starting.value ||
            update === "downloading" ||
            update === "checking"
              ? 1000
              : 5000);
      }
    }
  }

  // Every writer invalidates outstanding reads at both boundaries. A connect
  // may additionally accept in-flight "connecting" snapshots and cancellation.
  async function exclusive<T>(
    command: Operation,
    task: () => Promise<T>,
  ): Promise<T> {
    if (disposed || busy.value) throw new Error("请等待当前操作完成。");
    operation.value = command;
    revision++;
    try {
      return await task();
    } finally {
      revision++;
      if (!disposed) operation.value = null;
    }
  }

  async function run<T extends Mutation>(
    command: T,
    check: Check | null,
    ...params: Params<T>
  ) {
    if (busy.value || disposed) return false;
    const update = command === "check_update" || command === "download_update";
    if (update) updateError.value = "";
    else notice.value = null;
    try {
      return await exclusive(command, async () => {
        const snapshot = await bridge.snapshot(command, ...params);
        if (disposed) return false;
        if (snapshot.serviceUnavailable) {
          unavailable.value = snapshot.message || "无法联系后台服务";
          return false;
        }
        if (update) {
          apply(
            { ...status.value, clientUpdate: snapshot.clientUpdate },
            command,
          );
          nextRead = 0;
          return snapshot.clientUpdate.state !== "error";
        }
        if (check && !check(snapshot)) {
          // A rejected settings request must leave the original mode and
          // connection intact, even with older hosts returning an error state.
          if (
            command === "connect" ||
            command === "login" ||
            !snapshot.authenticated
          )
            apply(snapshot, command);
          fail(
            command === "upload_diagnostics"
              ? snapshot.diagnosticUploadMessage || "日志上报失败。"
              : snapshot.message || "操作未完成，请刷新后重试。",
          );
          nextRead = 0;
          return false;
        }
        apply(snapshot, command);
        return true;
      });
    } catch (error) {
      if (!disposed) {
        if (update) {
          updateError.value = errorText(error);
          if (command === "check_update") {
            nextUpdate = Date.now() + backoff;
            backoff = Math.min(backoff * 2, 30 * 60_000);
          }
        } else {
          fail(errorText(error));
          nextRead = 0;
        }
      }
      return false;
    } finally {
      if (!disposed && command === "connect") cancellationPending.value = false;
    }
  }
  function login(username: string, password: string) {
    return run("login", (s) => s.authenticated, {
      username: username.trim(),
      password,
    });
  }
  function logout() {
    return run("logout", (s) => !s.authenticated);
  }
  function changePassword(currentPassword: string, newPassword: string) {
    return run("change_password", (s) => s.authenticated, {
      currentPassword,
      newPassword,
    });
  }
  function invitationRequest(request: InvitationRequest) {
    return exclusive("invitation_request", async () => {
      const response = await bridge.invitation(request);
      if (disposed) throw new Error("窗口已关闭。");
      return response;
    });
  }
  function toggleConnection() {
    if (!canConnect.value) return;
    nextRead = 0;
    return connected.value || status.value.cleanupPending
      ? run("disconnect", (s) => s.state === "disconnected")
      : run(
          "connect",
          (s) =>
            isConnected(s) ||
            (s.state === "disconnected" && s.message === "已取消连接"),
        );
  }
  async function cancelConnection() {
    if (!canCancel.value || cancellationPending.value || disposed) return;
    const at = revision;
    cancellationPending.value = true;
    try {
      await bridge.signal("cancel_connect");
    } catch (error) {
      if (!disposed && at === revision && connecting.value) {
        cancellationPending.value = false;
        fail(errorText(error));
      }
    }
  }
  function selectNode(nodeId: string | null) {
    if (
      locked.value ||
      (nodeId && !availableNodes.value.some((n) => n.entryId === nodeId))
    )
      return;
    nextProbe = Date.now() + 15_000;
    return run(
      "select_node",
      (s) =>
        nodeId === null
          ? s.nodeSelection === "auto"
          : s.nodeSelection === "manual" && s.selectedNodeId === nodeId,
      { nodeId },
    );
  }
  function setMode(family: AddressFamily, mode: TrafficMode) {
    if (locked.value || !modesFor(status.value, family).includes(mode)) return;
    const ipv4Mode = family === "ipv4" ? mode : status.value.ipv4Mode;
    const ipv6Mode = family === "ipv6" ? mode : status.value.ipv6Mode;
    return run(
      "set_traffic_mode",
      (s) => s.ipv4Mode === ipv4Mode && s.ipv6Mode === ipv6Mode,
      { ipv4Mode, ipv6Mode },
    );
  }
  function setP2p(enabled: boolean) {
    return run("set_p2p", (s) => s.p2pEnabled === enabled, { enabled });
  }
  async function refreshNodes(background = false) {
    if (locked.value || disposed || !status.value.authenticated) return;
    nextProbe = Date.now() + 15_000;
    if (!background) notice.value = null;
    try {
      await exclusive("list_nodes", async () => {
        const snapshot = await bridge.snapshot("list_nodes");
        if (!disposed) apply(snapshot, "list_nodes");
      });
    } catch (error) {
      if (!disposed && (!background || !notice.value)) fail(errorText(error));
    }
  }

  async function refreshForwards(quotaOnly = false) {
    if (disposed || !status.value.authenticated || status.value.cleanupPending)
      return;
    if (busy.value) {
      if (!quotaOnly) hydrate = true;
      return;
    }
    // A post-mutation quota refresh must neither acknowledge errors from
    // other reads nor postpone a pending full sync.
    if (!quotaOnly) hydrate = false;
    try {
      await exclusive("list_port_forward_quota", async () => {
        for (const command of forwardReads) {
          try {
            const snapshot = await bridge.snapshot(command);
            if (disposed) return;
            apply(snapshot, command);
            if (!snapshot.authenticated || snapshot.serviceUnavailable) return;
            forwardErrors.delete(command);
          } catch (error) {
            if (!disposed) forwardErrors.set(command, errorText(error));
          }
          if (disposed || quotaOnly) break;
        }
      });
    } finally {
      if (!disposed) {
        if (!quotaOnly) nextForwards = Date.now() + 10_000;
        forwardingError.value = [...new Set(forwardErrors.values())].join(" ");
      }
    }
  }
  async function createForward(
    entryId: string | null,
    protocols: PortForwardProtocol[],
    targetPort: number,
  ) {
    const s = status.value;
    if (
      busy.value ||
      !connected.value ||
      !s.portForwardQuota.enabled ||
      !s.portForwardQuota.available ||
      !validPort(targetPort) ||
      (s.portForwardQuota.allowedTargetPorts &&
        !s.portForwardQuota.allowedTargetPorts.includes(targetPort)) ||
      !protocols.length
    )
      return false;
    const ids = new Set(s.portForwards.map((f) => f.forward_id));
    const created = await run(
      "create_port_forward",
      (result) =>
        result.portForwards.some(
          (f) =>
            !ids.has(f.forward_id) &&
            f.target_port === targetPort &&
            (!entryId || f.entry_id === entryId) &&
            (!s.deviceId || s.deviceId === f.device_id) &&
            f.protocols.length === protocols.length &&
            protocols.every((p) => f.protocols.includes(p)) &&
            ["pending", "applying", "active"].includes(f.state),
        ),
      { entryId, protocols, targetPort },
    );
    await refreshForwards(true);
    return created;
  }
  async function releaseForward(forwardId: string) {
    if (
      busy.value ||
      !status.value.portForwards.some(
        (f) =>
          f.forward_id === forwardId &&
          !["releasing", "released", "expired"].includes(f.state),
      )
    )
      return false;
    const released = await run(
      "release_port_forward",
      (s) =>
        !s.portForwards.some(
          (f) =>
            f.forward_id === forwardId &&
            !["releasing", "released", "expired"].includes(f.state),
        ),
      { forwardId },
    );
    await refreshForwards(true);
    if (released) nextForwards = Date.now() + 2_000;
    return released;
  }
  function checkUpdate() {
    if (
      busy.value ||
      ["checking", "downloading", "ready"].includes(
        status.value.clientUpdate.state,
      )
    )
      return;
    nextUpdate = Infinity;
    return run("check_update", null, { channel: "stable" });
  }
  function downloadUpdate() {
    if (
      !status.value.clientUpdate.availableVersion ||
      !["available", "error"].includes(status.value.clientUpdate.state)
    )
      return;
    return run("download_update", null, { channel: "stable" });
  }
  async function installUpdate() {
    if (
      busy.value ||
      disposed ||
      connected.value ||
      !status.value.clientUpdate.ready
    )
      return;
    updateError.value = "";
    try {
      await exclusive("install_update", () => bridge.signal("install_update"));
    } catch (error) {
      if (!disposed) updateError.value = errorText(error);
    }
  }
  function uploadDiagnostics() {
    return run(
      "upload_diagnostics",
      (s) => s.diagnosticUploadState === "uploaded",
    );
  }

  async function tick(
    onForwardPage: boolean,
    visible = true,
    dialogOpen = false,
  ) {
    if (disposed) return;
    now.value = Date.now();
    if (!visible && !connecting.value && !disconnecting.value) return;
    if (now.value >= nextRead) await refresh();
    if (
      disposed ||
      busy.value ||
      syncing.value ||
      dialogOpen ||
      status.value.cleanupPending
    )
      return;
    if (now.value >= nextUpdate) await checkUpdate();
    if (disposed || busy.value || !status.value.authenticated) return;
    if (hydrate || (onForwardPage && now.value >= nextForwards))
      await refreshForwards();
    if (!disposed && now.value >= nextProbe && !locked.value)
      await refreshNodes(true);
  }

  function dispose() {
    disposed = true;
    revision++;
  }
  return {
    status,
    operation,
    starting,
    syncing,
    unavailable,
    notice,
    lastError,
    updateError,
    forwardingError,
    lastUpdated,
    busy,
    connected,
    connecting,
    disconnecting,
    locked,
    canConnect,
    canCancel,
    cancellationPending,
    selectedNode,
    availableNodes,
    automatic,
    elapsed,
    nodeLabel,
    connectionLabel,
    tick,
    dispose,
    refresh,
    login,
    logout,
    invitationRequest,
    changePassword,
    toggleConnection,
    cancelConnection,
    selectNode,
    setMode,
    setP2p,
    refreshNodes,
    refreshForwards,
    createForward,
    releaseForward,
    checkUpdate,
    downloadUpdate,
    installUpdate,
    uploadDiagnostics,
  };
}
