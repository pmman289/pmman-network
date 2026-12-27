<script setup lang="ts">
import { computed, ref, shallowRef } from "vue";
import {
  Check,
  RefreshCw,
  Search,
  Server,
  X,
  Zap,
  Radio,
  RadioTower,
  Signal,
  SignalZero,
} from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { latency, nodeGroups, rateLimit } from "../utils/network";

const {
  status,
  operation,
  locked,
  connected,
  automatic,
  selectedNode,
  availableNodes,
  selectNode,
  refreshNodes,
} = useClient();
const search = ref("");
const pending = computed(
  () => operation.value === "select_node" || operation.value === "list_nodes",
);
// Live probes can change which entry sorts first between pointer down and
// pointer up. Keep the current order while the list has focus or a pointer.
const order = shallowRef<ReadonlyMap<string, number>>();
const groups = computed(() =>
  nodeGroups(status.value.nodes, search.value, order.value),
);
function holdOrder() {
  order.value ??= new Map(
    groups.value
      .flatMap((group) => group.entries)
      .map((entry, i) => [entry.entryId, i]),
  );
}
function releaseOrder(event: FocusEvent | MouseEvent) {
  const list = event.currentTarget;
  if (!(list instanceof HTMLElement) || list.matches(":hover, :focus-within"))
    return;
  if (event.relatedTarget instanceof Node && list.contains(event.relatedTarget))
    return;
  order.value = undefined;
}
</script>
<template>
  <div class="spread node-tools">
    <div class="search-box">
      <Search :size="16" />
      <input
        v-model="search"
        type="search"
        placeholder="名称、区域或 ID"
        aria-label="搜索节点"
      />
      <button
        v-if="search"
        class="icon-button"
        aria-label="清除搜索"
        @click="search = ''"
      >
        <X :size="14" />
      </button>
    </div>
    <button
      class="button"
      :aria-disabled="locked"
      :disabled="locked && !pending"
      @click="refreshNodes()"
    >
      <RefreshCw :size="15" :class="{ spin: operation === 'list_nodes' }" />{{
        operation === "list_nodes" ? "刷新中…" : "刷新节点"
      }}
    </button>
  </div>
  <p v-if="connected" class="hint">
    正在使用
    {{ selectedNode?.name || status.selectedNodeName }}，断开后可切换节点。
  </p>
  <button
    class="entry automatic sheet"
    :aria-pressed="automatic"
    :disabled="locked && !pending"
    :aria-disabled="locked"
    @click="selectNode(null)"
  >
    <span class="field-icon"><Zap :size="20" /></span>
    <span class="grow">
      <strong>自动选择</strong>
      <small>优先使用延迟最低的可用入口</small>
    </span>
    <span class="choice-mark"><Check v-if="automatic" :size="14" /></span>
  </button>
  <div
    v-if="groups.length"
    class="stack node-catalog"
    @mouseenter="holdOrder"
    @mouseleave="releaseOrder"
    @focusin="holdOrder"
    @focusout="releaseOrder"
  >
    <div class="muted line" role="status">
      <Radio :size="16" />
      <span v-if="search.trim()"
        >找到
        {{ groups.reduce((sum, group) => sum + group.entries.length, 0) }}
        个匹配入口</span
      >
      <span v-else
        >{{ availableNodes.length }} / {{ status.nodes.length }} 个入口可用{{
          connected ? "" : "，选择将在下次连接时生效。"
        }}</span
      >
    </div>
    <section v-for="group in groups" :key="group.region" class="entry-group">
      <h2>
        {{ group.region }} <span class="muted">{{ group.entries.length }}</span>
      </h2>
      <div class="sheet node-group">
        <button
          v-for="node in group.entries"
          :key="node.entryId"
          class="entry"
          :aria-label="`选择节点 ${node.name}，${node.probeMode.toUpperCase()} ${latency(node)}，${rateLimit(node.rateLimit)}`"
          :aria-pressed="!automatic && node.entryId === status.selectedNodeId"
          :disabled="(locked && !pending) || !node.healthy"
          :aria-disabled="locked || !node.healthy"
          :class="{ unhealthy: !node.healthy }"
          @click="selectNode(node.entryId)"
        >
          <span class="field-icon"><RadioTower :size="18" /></span>
          <span class="grow">
            <strong
              >{{ node.name
              }}<small
                v-if="connected && node.entryId === status.selectedNodeId"
                class="good"
                >当前连接</small
              ></strong
            >
            <small class="mono">物理节点 {{ node.physicalNodeId }}</small>
          </span>
          <small class="rate">{{ rateLimit(node.rateLimit) }}</small>
          <span class="entry-latency">
            <strong :class="{ good: node.healthy && node.latencyMs != null }">
              <Signal
                v-if="node.healthy && node.latencyMs != null"
                :size="15"
              />
              <SignalZero v-else-if="!node.healthy" :size="15" />
              {{ latency(node) }} </strong
            ><small>{{ node.probeMode.toUpperCase() }}</small></span
          >
          <span class="choice-mark"
            ><Check
              v-if="!automatic && node.entryId === status.selectedNodeId"
              :size="14"
          /></span>
        </button>
      </div>
    </section>
  </div>
  <section v-else class="empty sheet">
    <span class="field-icon"><Server :size="25" /></span>
    <h2>{{ search ? "没有匹配的节点" : "还没有可用节点" }}</h2>
    <button v-if="search" class="link" @click="search = ''">清除搜索</button>
    <p v-else>请刷新节点列表，或联系管理员检查接入权限。</p>
  </section>
</template>
