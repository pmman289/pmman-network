<script setup lang="ts">
import { computed } from "vue";
import {
  ArrowDownToLine,
  Check,
  ChevronRight,
  Clock3,
  Copy,
  LoaderCircle,
  Power,
  RefreshCw,
  Server,
  Settings2,
  ShieldCheck,
  Signal,
  X,
  Zap,
} from "@lucide/vue";
import SignalWave from "../../shared/ui/SignalWave.vue";
import AddressText from "../components/AddressText.vue";
import StatusNotice from "../components/StatusNotice.vue";
import { useClient } from "../composables/useClient";
import { useCopy } from "../composables/useCopy";
import { displayAddress, latency } from "../utils/network";
import { modeLabels } from "../types/client";

const {
  status,
  connected,
  connecting,
  disconnecting,
  connectionLabel,
  canConnect,
  canCancel,
  cancellationPending,
  toggleConnection,
  cancelConnection,
  automatic,
  selectedNode,
  nodeLabel,
  elapsed,
  page,
  panel,
  settingsSection,
  availableNodes,
  unavailable,
  notice,
} = useClient();
const { copy, feedback } = useCopy();
const working = computed(() => connecting.value || disconnecting.value);
const failed = computed(() => status.value.state === "error");
const heading = computed(() =>
  connected.value && !working.value && !unavailable.value
    ? "内部网络已就绪"
    : connectionLabel.value,
);
const requiresUpdate = computed(
  () =>
    status.value.clientUpdate.mandatory &&
    !status.value.cleanupPending &&
    !connected.value &&
    !working.value,
);
const phase = computed(() => {
  if (unavailable.value) return "offline";
  if (working.value) return disconnecting.value ? "leaving" : "joining";
  if (failed.value || status.value.cleanupPending) return "failed";
  return connected.value ? "online" : "idle";
});
const action = computed(() => {
  if (canCancel.value)
    return cancellationPending.value ? "正在取消…" : "取消连接";
  if (requiresUpdate.value) return "查看更新";
  if (disconnecting.value) return "断开中…";
  if (connecting.value) return "连接中…";
  if (status.value.cleanupPending) return "重试清理";
  if (connected.value) return "断开连接";
  return failed.value ? "重新连接" : "连接内网";
});
const blocked = computed(() =>
  canCancel.value
    ? cancellationPending.value
    : !requiresUpdate.value && !canConnect.value,
);
function ignoreRepeat(event: KeyboardEvent) {
  if (event.repeat) event.preventDefault();
}
function activate() {
  // Keep the focused button mounted while its command is pending, including
  // the moment the service announces an available cancellation.
  if (blocked.value) return;
  if (canCancel.value) return cancelConnection();
  if (requiresUpdate.value) {
    panel.value = "update";
    return;
  }
  return toggleConnection();
}
const hint = computed(() => {
  if (unavailable.value) return "等待后台服务恢复";
  if (cancellationPending.value) return "正在取消连接…";
  if (disconnecting.value) return "正在清理隧道和路由…";
  if (connecting.value)
    return status.value.state === "connecting"
      ? status.value.message
      : "正在建立安全连接…";
  if (status.value.cleanupPending)
    return "隧道或路由尚未清理完成，可重试或上报诊断日志。";
  if (connected.value) return "WireGuard 加密连接";
  if (status.value.clientUpdate.mandatory)
    return "当前版本需要更新，安装后可连接。";
  if (!availableNodes.value.length)
    return "暂无可用入口，请刷新节点或联系管理员。";
  if (!automatic.value && !selectedNode.value?.healthy)
    return "所选入口不可用，请切换节点。";
  if (failed.value) return "可稍后重试，或在「连接详情」中查看诊断信息。";
  return "连接后可访问已授权的内部资源。";
});
const mode = computed(() => {
  const { ipv4Mode: v4, ipv6Mode: v6 } = status.value;
  return v4 === v6 ? modeLabels[v4] : "双栈独立配置";
});
const addresses = computed(() => [
  {
    family: "IPv4",
    mode: status.value.ipv4Mode,
    ip: displayAddress(status.value.ipv4),
  },
  {
    family: "IPv6",
    mode: status.value.ipv6Mode,
    ip: displayAddress(status.value.ipv6),
  },
]);
function goSettings() {
  settingsSection.value = "network";
  page.value = "settings";
}
</script>

<template>
  <section
    class="connection sheet"
    :class="[phase, { working }]"
    aria-labelledby="connection-title"
  >
    <div class="signal-stage">
      <div class="signal-field"><SignalWave /></div>
      <div class="dial">
        <span class="halo" aria-hidden="true"></span>
        <button
          class="power-control"
          :aria-disabled="blocked"
          :disabled="blocked && !working"
          aria-describedby="state-hint"
          @keydown.enter="ignoreRepeat"
          @click="activate"
        >
          <span :key="action" class="power-face">
            <X v-if="canCancel && !cancellationPending" :size="38" />
            <LoaderCircle v-else-if="working" class="spin" :size="38" />
            <ArrowDownToLine v-else-if="requiresUpdate" :size="38" />
            <RefreshCw v-else-if="status.cleanupPending || failed" :size="34" />
            <Power v-else :size="39" />
            {{ action }}
          </span>
        </button>
      </div>
    </div>
    <div role="status" class="connection-state">
      <h2 id="connection-title" :key="phase">
        <ShieldCheck v-if="phase === 'online'" :size="24" aria-hidden="true" />
        {{ heading }}
      </h2>
      <div class="status-description">
        <span id="state-hint">{{ hint }}</span>
        <span
          v-if="phase === 'online'"
          class="timer"
          title="从本窗口检测到本次连接时起计时"
          aria-live="off"
        >
          <Clock3 :size="15" />{{ elapsed }}
        </span>
      </div>
    </div>
  </section>

  <StatusNotice
    v-if="notice"
    :kind="notice.kind"
    :text="notice.text"
    closable
    @close="notice = null"
  />
  <div class="routing sheet">
    <button class="node-choice" @click="page = 'nodes'">
      <span class="field-icon"
        ><Zap v-if="automatic && !connected" :size="20" /><Server
          v-else
          :size="20"
      /></span>
      <span class="grow">
        <small>连接节点</small>
        <strong>{{ nodeLabel }}</strong>
      </span>
      <span
        v-if="selectedNode && (connected || !automatic)"
        class="line metric"
        :class="{
          good: selectedNode.healthy && selectedNode.latencyMs != null,
          unreachable: !selectedNode.healthy,
        }"
      >
        <Signal
          v-if="selectedNode.healthy && selectedNode.latencyMs != null"
          :size="16"
        />{{ latency(selectedNode) }}
      </span>
      <span v-else-if="automatic && !connected" class="muted strategy"
        >低延迟优先</span
      >
      <ChevronRight class="arrow" :size="17" />
    </button>
    <button class="mode-choice" @click="goSettings">
      <span class="field-icon"><Settings2 :size="20" /></span>
      <span class="grow"
        ><small>流量模式</small><strong>{{ mode }}</strong></span
      >
      <ChevronRight class="arrow" :size="17" />
    </button>
  </div>
  <section class="addresses sheet" aria-labelledby="addresses">
    <h2 id="addresses">内网地址</h2>
    <div v-for="item in addresses" :key="item.family" class="address-row">
      <strong class="family-tag">{{ item.family }}</strong>
      <span v-if="connected && item.ip" class="line">
        <AddressText :address="item.ip" />
        <button
          class="icon-button"
          :aria-label="`复制 ${item.family} 地址`"
          @click="copy(item.ip, `${item.family} 地址`)"
        >
          <Check
            v-if="feedback === `${item.family} 地址已复制。`"
            :size="16"
            class="good checkmark"
          />
          <Copy v-else :size="15" />
        </button>
      </span>
      <span v-else class="muted">{{
        connected ? "未分配" : "连接后分配"
      }}</span>
      <span class="muted">{{ modeLabels[item.mode] }}</span>
    </div>
    <p v-if="feedback" role="status" class="feedback">{{ feedback }}</p>
  </section>
</template>
