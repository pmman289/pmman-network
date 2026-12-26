<script setup lang="ts">
import { computed } from "vue";
import {
  ChevronRight,
  Copy,
  Laptop,
  LoaderCircle,
  LockKeyhole,
  Power,
  Server,
  ShieldAlert,
  Unlink2,
  Clock3,
  Settings2,
  Wifi,
} from "@lucide/vue";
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
} = useClient();
const { copy, feedback } = useCopy();
const working = computed(() => connecting.value || disconnecting.value);
const failed = computed(() => status.value.state === "error");
const heading = computed(() =>
  connected.value && !working.value && !unavailable.value
    ? "内部网络已就绪"
    : connectionLabel.value,
);
const action = computed(() =>
  disconnecting.value
    ? "断开中…"
    : connecting.value
      ? "连接中…"
      : status.value.cleanupPending
        ? "重试清理"
        : connected.value
          ? "断开连接"
          : failed.value
            ? "重新连接"
            : "连接内网",
);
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
  if (failed.value) return "检查网络或更换节点后重试。";
  return "连接后可访问已授权的内部资源。";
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
    class="connection"
    :class="{
      online: connected && !unavailable,
      working,
      failed: failed && !working,
    }"
    aria-labelledby="connection-title"
  >
    <div class="route" aria-hidden="true">
      <Laptop :size="25" />
      <span class="route-line"></span>
      <span class="route-step">
        <LoaderCircle v-if="working" :size="24" class="spin" />
        <ShieldAlert v-else-if="unavailable || failed" :size="24" />
        <LockKeyhole v-else-if="connected" :size="23" />
        <Unlink2 v-else :size="23" />
      </span>
      <span class="route-line"></span>
      <Server :size="25" />
    </div>
    <div role="status">
      <h2 id="connection-title">{{ heading }}</h2>
      <div class="status-description">
        <span>{{ hint }}</span>
        <span
          v-if="connected && !working && !unavailable"
          class="timer"
          title="从本窗口检测到本次连接时起计时"
          aria-live="off"
        >
          <Clock3 :size="14" />{{ elapsed }}
        </span>
      </div>
    </div>
    <div class="actions connect-actions">
      <button
        v-if="canCancel"
        class="button large"
        :disabled="cancellationPending"
        @click="cancelConnection"
      >
        <LoaderCircle v-if="cancellationPending" :size="17" class="spin" />
        {{ cancellationPending ? "正在取消…" : "取消连接" }}
      </button>
      <button
        v-else-if="
          status.clientUpdate.mandatory &&
          !status.cleanupPending &&
          !connected &&
          !working
        "
        class="button primary large"
        @click="panel = 'update'"
      >
        查看更新
      </button>
      <button
        v-else
        class="button large"
        :class="connected && !working ? 'disconnect' : 'primary'"
        :disabled="!canConnect"
        @click="toggleConnection"
      >
        <LoaderCircle v-if="working" :size="17" class="spin" /><Power
          v-else
          :size="17"
        />{{ action }}
      </button>
    </div>
  </section>
  <button class="node-choice" @click="page = 'nodes'">
    <span class="field-icon"><Server :size="19" /></span>
    <span class="grow">
      <span class="muted">连接节点</span>
      <strong>{{ nodeLabel }}</strong>
    </span>
    <span v-if="selectedNode && (connected || !automatic)" class="line metric">
      <Wifi :size="15" />{{ latency(selectedNode) }}
    </span>
    <span v-else class="muted">低延迟优先</span>
    <ChevronRight :size="17" />
  </button>
  <section aria-labelledby="addresses">
    <div class="spread">
      <h2 id="addresses">内网地址</h2>
      <button class="link" @click="goSettings">
        <Settings2 :size="16" />流量模式
      </button>
    </div>
    <div class="rows">
      <div v-for="item in addresses" :key="item.family" class="address-row">
        <strong>{{ item.family }}</strong>
        <span v-if="connected && item.ip" class="mono line">
          {{ item.ip
          }}<button
            class="icon-button"
            :aria-label="`复制 ${item.family} 地址`"
            @click="copy(item.ip, `${item.family} 地址`)"
          >
            <Copy :size="15" />
          </button>
        </span>
        <span v-else class="muted">{{
          connected ? "未分配" : "连接后分配"
        }}</span>
        <span>{{ modeLabels[item.mode] }}</span>
      </div>
    </div>
    <p v-if="feedback" role="status" class="feedback">{{ feedback }}</p>
  </section>
</template>
