<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import {
  ArrowRight,
  Copy,
  Layers3,
  LoaderCircle,
  Plus,
  RefreshCw,
  X,
} from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { useCopy } from "../composables/useCopy";
import {
  endpoint,
  forwardChoices,
  supports,
  validPort,
} from "../utils/network";
import { forwardStateLabel } from "../utils/presentation";
import type { PortForward, PortForwardProtocol } from "../types/client";
import StatusNotice from "../components/StatusNotice.vue";
import ClientDialog from "../components/ClientDialog.vue";

const {
  status,
  connected,
  busy,
  operation,
  forwardingError,
  refreshForwards,
  createForward,
  releaseForward,
} = useClient();
const { copy, feedback } = useCopy();
const quota = computed(() => status.value.portForwardQuota);
const creating = ref(false);
const entryId = ref("");
const protocols = ref<PortForwardProtocol[]>(["tcp"]);
const port = ref<number | string>("");
const portInput = ref<HTMLInputElement>();
const createButton = ref<HTMLButtonElement>();
const completed = ref("");
const releasing = ref("");
const candidate = ref<PortForward | null>(null);
const showHistory = ref(false);
const currentLeases = computed(() =>
  status.value.portForwards.filter(
    (item) => !["released", "expired"].includes(item.state),
  ),
);
const history = computed(() =>
  status.value.portForwards.filter((item) =>
    ["released", "expired"].includes(item.state),
  ),
);
const visibleLeases = computed(() =>
  showHistory.value ? history.value : currentLeases.value,
);
watch(
  () => status.value.userId,
  () => {
    candidate.value = null;
    showHistory.value = false;
    completed.value = "";
  },
);

const entries = computed(() =>
  forwardChoices(status.value.nodes, status.value.portForwardEntries),
);
const matches = computed(() =>
  entries.value.filter((entry) => supports(entry, protocols.value)),
);
const selected = computed(() =>
  entryId.value
    ? matches.value.find((entry) => entry.entry_id === entryId.value)
    : matches.value[0],
);
const refreshing = computed(() =>
  operation.value?.startsWith("list_port_forward"),
);
const allowed = computed(
  () => connected.value && quota.value.enabled && quota.value.available > 0,
);
const editingLocked = computed(
  () => !allowed.value || operation.value === "create_port_forward",
);
const problem = computed(() => {
  if (!connected.value) return "连接内网后可创建转发。";
  if (!quota.value.enabled) return "账户未启用端口转发，请联系管理员。";
  if (!quota.value.available) return "配额已用完，释放现有转发后可重新创建。";
  if (!protocols.value.length) return "请至少选择一种协议。";
  if (
    !selected.value &&
    (entryId.value || status.value.portForwardEntries.length)
  )
    return "没有符合当前协议的可用入口，请调整协议或刷新后重试。";
  if (port.value !== "" && !validPort(port.value))
    return "目标端口须为 1 到 65535 之间的整数。";
  if (
    quota.value.allowedTargetPorts &&
    (!quota.value.allowedTargetPorts.length ||
      (validPort(port.value) &&
        !quota.value.allowedTargetPorts.includes(port.value)))
  )
    return "该目标端口未获授权，请选择允许的端口。";
  return "";
});
function publicAddress(forward: PortForward) {
  return endpoint(
    forward.public_host || forward.public_address,
    forward.public_port,
  );
}
async function toggleForm() {
  creating.value = !creating.value;
  completed.value = "";
  if (creating.value) {
    entryId.value = "";
    protocols.value =
      entries.value.length &&
      !entries.value.some((e) => e.protocols.includes("tcp"))
        ? ["udp"]
        : ["tcp"];
    port.value = "";
  }
  await nextTick();
  (creating.value ? portInput.value : createButton.value)?.focus();
}
async function submit() {
  if (problem.value || !validPort(port.value) || busy.value) return;
  // An empty entry list on older services delegates selection to the master.
  const ok = await createForward(
    selected.value?.entry_id ?? null,
    [...protocols.value],
    port.value,
  );
  if (ok) {
    await toggleForm();
    showHistory.value = false;
    completed.value = "已提交端口转发，请查看节点同步状态。";
  }
}
async function release() {
  const forward = candidate.value;
  if (!forward || busy.value) return;
  releasing.value = forward.forward_id;
  completed.value = "";
  try {
    if (await releaseForward(forward.forward_id)) {
      const waiting = currentLeases.value.some(
        (f) => f.forward_id === forward.forward_id,
      );
      completed.value = waiting
        ? "已提交释放请求，等待节点确认。"
        : "已提交释放请求。";
    }
  } finally {
    candidate.value = null;
    releasing.value = "";
  }
}
watch(connected, (value) => {
  if (!value) creating.value = false;
});
</script>
<template>
  <div class="spread sheet quota">
    <div
      v-if="quota.enabled && quota.limit > 0"
      class="quota-chart"
      aria-hidden="true"
    >
      <svg
        viewBox="0 0 48 48"
        width="48"
        height="48"
        fill="none"
        stroke-width="4"
      >
        <circle cx="24" cy="24" r="20" stroke="var(--border)" />
        <circle
          cx="24"
          cy="24"
          r="20"
          stroke="var(--accent)"
          pathLength="100"
          stroke-dasharray="100"
          :stroke-dashoffset="
            100 - Math.min(100, (100 * quota.used) / quota.limit)
          "
          transform="rotate(-90 24 24)"
        />
      </svg>
      <Layers3 :size="19" />
    </div>
    <span v-else class="field-icon"><Layers3 :size="19" /></span>
    <div class="grow">
      <h2>端口转发配额</h2>
      <small v-if="quota.enabled"
        >已用 {{ quota.used }} / {{ quota.limit }} 个，剩余
        {{ quota.available }} 个</small
      >
      <small v-else>{{ refreshing ? "正在读取配额…" : "未启用" }}</small>
    </div>
    <div class="actions">
      <button
        class="icon-button"
        title="刷新配额和转发列表"
        aria-label="刷新配额和转发列表"
        :disabled="busy"
        @click="refreshForwards()"
      >
        <RefreshCw :size="17" :class="{ spin: refreshing }" />
      </button>
      <button
        ref="createButton"
        class="button"
        :class="{ primary: !creating }"
        :disabled="
          !creating ? busy || !allowed : operation === 'create_port_forward'
        "
        :aria-expanded="creating"
        @click="toggleForm"
      >
        <X v-if="creating" :size="16" /><Plus v-else :size="16" />{{
          creating ? "取消创建" : "创建转发"
        }}
      </button>
    </div>
  </div>
  <StatusNotice
    v-if="forwardingError"
    kind="warning"
    :text="forwardingError"
    summary-text="未能完整刷新转发信息，请重新同步。"
  />
  <p v-if="!allowed && !refreshing" class="hint">{{ problem }}</p>
  <form
    v-if="creating"
    class="forward-form setting-box sheet"
    aria-label="创建端口转发"
    novalidate
    @submit.prevent="submit"
  >
    <div class="section-heading">
      <h2>创建端口转发</h2>
      <small v-if="quota.allowedTargetPorts"
        >允许的目标端口 ·
        {{ quota.allowedTargetPorts.join("、") || "无" }}</small
      >
      <p>公网端口由主控分配。请确认目标服务可以对公网开放。</p>
    </div>
    <div class="field">
      <label for="target-port">客户端目标端口</label>
      <input
        id="target-port"
        ref="portInput"
        v-model.number="port"
        type="number"
        inputmode="numeric"
        min="1"
        max="65535"
        step="1"
        placeholder="1 – 65535"
        :disabled="editingLocked"
        required
        :aria-invalid="port !== '' && !validPort(port)"
      />
    </div>
    <fieldset>
      <legend>转发协议</legend>
      <div class="actions">
        <label
          v-for="protocol in ['tcp', 'udp'] as const"
          :key="protocol"
          class="check"
        >
          <input
            v-model="protocols"
            type="checkbox"
            :value="protocol"
            :disabled="editingLocked"
          />{{ protocol.toUpperCase() }}
        </label>
      </div>
      <small>同时选中 TCP 和 UDP 只占一个配额。</small>
    </fieldset>
    <div class="field">
      <label for="entry">公网入口</label>
      <select id="entry" v-model="entryId" :disabled="editingLocked">
        <option value="">自动选择</option>
        <option v-if="entryId && !selected" :value="entryId" disabled>
          原入口不可用，请重新选择
        </option>
        <option
          v-for="entry in matches"
          :key="entry.entry_id"
          :value="entry.entry_id"
        >
          {{ entry.name }} · {{ entry.family === "ipv4" ? "IPv4" : "IPv6" }} ·
          {{ entry.latencyMs == null ? "延迟待测" : `${entry.latencyMs} ms` }} ·
          剩余 {{ entry.available_ports }}
        </option>
      </select>
      <small v-if="selected"
        >可用 · {{ selected.name }} ·
        {{ selected.family === "ipv4" ? "IPv4" : "IPv6" }} ·
        {{ selected.protocols.join(" / ").toUpperCase() }} · 剩余
        {{ selected.available_ports }} 个端口</small
      >
      <small v-else-if="!problem">主控将按账户权限和可用容量分配入口。</small>
    </div>
    <p v-if="allowed && problem" class="form-error" role="alert">
      {{ problem }}
    </p>
    <div class="actions">
      <button
        class="button primary"
        type="submit"
        :disabled="busy || Boolean(problem) || !validPort(port)"
      >
        <LoaderCircle
          v-if="operation === 'create_port_forward'"
          :size="16"
          class="spin"
        />
        {{ operation === "create_port_forward" ? "正在创建…" : "创建转发" }}
      </button>
    </div>
  </form>
  <p v-if="feedback || completed" class="feedback" role="status">
    {{ feedback || completed }}
  </p>
  <section aria-labelledby="leases-title" class="sheet list-panel leases">
    <div class="spread">
      <h2 id="leases-title">我的转发</h2>
      <div class="tabs" role="group" aria-label="转发记录">
        <button :aria-pressed="!showHistory" @click="showHistory = false">
          当前 · {{ currentLeases.length }}
        </button>
        <button :aria-pressed="showHistory" @click="showHistory = true">
          历史 · {{ history.length }}
        </button>
      </div>
    </div>
    <p v-if="showHistory" class="muted">
      已释放或过期的地址可能已重新分配，请勿继续使用。
    </p>
    <div v-if="visibleLeases.length" class="rows">
      <article
        v-for="forward in visibleLeases"
        :key="forward.forward_id"
        class="lease spread"
      >
        <div class="grow">
          <div class="line">
            <strong class="mono">{{ publicAddress(forward) }}</strong>
            <button
              v-if="forward.state === 'active'"
              class="icon-button"
              :aria-label="`复制公网地址 ${publicAddress(forward)}`"
              @click="copy(publicAddress(forward), '公网地址')"
            >
              <Copy :size="15" />
            </button>
          </div>
          <small class="line"
            >{{ forward.protocols.join(" + ").toUpperCase() }}
            <ArrowRight :size="14" />
            <span class="mono">{{
              endpoint(forward.target_address, forward.target_port)
            }}</span>
          </small>
          <small v-if="forward.error_message" class="form-error">{{
            forward.error_message
          }}</small>
        </div>
        <span
          class="status-label"
          :class="{ direct: forward.state === 'active' }"
          >{{ forwardStateLabel(forward.state) }}</span
        >
        <button
          v-if="!['released', 'expired'].includes(forward.state)"
          class="button destructive"
          :title="`释放 ${publicAddress(forward)}，将停止从该入口访问本机`"
          :disabled="busy || forward.state === 'releasing'"
          @click="candidate = forward"
        >
          {{
            releasing === forward.forward_id || forward.state === "releasing"
              ? "释放中…"
              : "释放"
          }}
        </button>
      </article>
    </div>
    <div v-else class="empty">
      <span class="field-icon"><Layers3 :size="26" /></span>
      <p>
        {{
          refreshing
            ? "正在同步转发列表…"
            : showHistory
              ? "暂无历史记录"
              : "暂无端口转发"
        }}
      </p>
    </div>
  </section>
  <ClientDialog
    v-if="candidate"
    title="释放端口转发"
    close-label="取消释放"
    :pending="!!releasing"
    :dismiss="() => (candidate = null)"
  >
    <p>释放后将停止通过以下公网地址访问目标端口。节点确认后，额度才会恢复。</p>
    <p class="mono">
      {{ candidate.protocols.join(" + ").toUpperCase() }} ·
      {{ publicAddress(candidate) }} →
      {{ endpoint(candidate.target_address, candidate.target_port) }}
    </p>
    <template #footer>
      <button class="button" :disabled="!!releasing" @click="candidate = null">
        取消
      </button>
      <button
        class="button danger"
        :disabled="busy || !!releasing"
        @click="release"
      >
        {{ releasing ? "正在提交…" : "确认释放" }}
      </button>
    </template>
  </ClientDialog>
</template>
