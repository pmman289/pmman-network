<script setup lang="ts">
import { computed, ref } from "vue";
import { Check, RefreshCw, Search, Server, X, Zap } from "@lucide/vue";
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
const groups = computed(() => nodeGroups(status.value.nodes, search.value));
</script>
<template>
  <div class="spread">
    <div class="search-box">
      <Search :size="16" />
      <input
        v-model="search"
        type="search"
        placeholder="搜索名称、区域或节点 ID"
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
    <button class="button" :disabled="locked" @click="refreshNodes()">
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
    class="entry automatic"
    :aria-pressed="automatic"
    :disabled="locked"
    @click="selectNode(null)"
  >
    <Zap :size="20" />
    <span class="grow">
      <strong>自动选择</strong>
      <small>连接时优先选择延迟最低的可用入口</small>
    </span>
    <Check v-if="automatic" :size="18" />
  </button>
  <div v-if="groups.length" class="stack">
    <div class="muted">
      共 {{ status.nodes.length }} 个接入入口，{{ availableNodes.length }}
      个可用。选择将在下次连接时生效。
    </div>
    <section v-for="group in groups" :key="group.region" class="entry-group">
      <h2>
        {{ group.region }} <span class="muted">{{ group.entries.length }}</span>
      </h2>
      <button
        v-for="node in group.entries"
        :key="node.entryId"
        class="entry"
        :aria-label="`选择节点 ${node.name}，${node.probeMode.toUpperCase()} ${latency(node)}，${rateLimit(node.rateLimit)}`"
        :aria-pressed="!automatic && node.entryId === status.selectedNodeId"
        :disabled="locked || !node.healthy"
        :class="{ unhealthy: !node.healthy }"
        @click="selectNode(node.entryId)"
      >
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
        <span class="entry-latency"
          ><strong>{{ latency(node) }}</strong
          ><small>{{ node.probeMode.toUpperCase() }}</small></span
        >
        <span class="choice-mark"
          ><Check
            v-if="!automatic && node.entryId === status.selectedNodeId"
            :size="17"
        /></span>
      </button>
    </section>
  </div>
  <section v-else class="empty">
    <Server :size="26" />
    <h2>{{ search ? "没有匹配的节点" : "还没有可用节点" }}</h2>
    <button v-if="search" class="link" @click="search = ''">清除搜索</button>
    <p v-else>请刷新节点列表，或联系管理员检查接入权限。</p>
  </section>
</template>
