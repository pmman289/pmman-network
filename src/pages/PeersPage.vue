<script setup lang="ts">
import { computed } from "vue";
import { LoaderCircle, Network } from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { p2pSummary } from "../utils/presentation";
import { displayAddress, bytes } from "../utils/network";
import type { PeerStatus } from "../types/client";

const { status, busy, operation, connected, setP2p } = useClient();
const paths: Record<PeerStatus["path"], string> = {
  idle: "待访问",
  probing: "尝试直连 · 中转承载",
  direct: "P2P 直连",
  relay: "节点中转",
};
const summary = computed(() =>
  p2pSummary(status.value.p2pMessage, status.value.p2pEnabled, connected.value),
);
</script>
<template>
  <section class="setting-box">
    <div class="spread">
      <div class="section-heading grow">
        <h2 id="peer-toggle">开启 P2P 直连</h2>
        <p>双方均允许时优先直连，无法直连时使用节点中转。切换不会断开隧道。</p>
      </div>
      <button
        role="switch"
        class="switch"
        :aria-checked="status.p2pEnabled"
        :disabled="busy"
        aria-labelledby="peer-toggle"
        @click="setP2p(!status.p2pEnabled)"
      >
        <LoaderCircle v-if="operation === 'set_p2p'" :size="15" class="spin" />
        {{ status.p2pEnabled ? "已开启" : "已关闭" }}
        <span></span>
      </button>
    </div>
    <div class="hint" role="status">{{ summary }}</div>
  </section>
  <section aria-labelledby="peers-heading">
    <h2 id="peers-heading">在线设备</h2>
    <div v-if="connected && status.p2pPeers.length" class="rows">
      <details
        v-for="peer in status.p2pPeers"
        :key="peer.deviceId"
        class="peer"
      >
        <summary>
          <span class="grow">
            <strong>{{ peer.username }}</strong>
            <small class="mono"
              >{{ displayAddress(peer.ipv4) }} ·
              {{ displayAddress(peer.ipv6) }}</small
            >
          </span>
          <span class="peer-state" :class="{ good: peer.path === 'direct' }"
            >{{ paths[peer.path] }}
            <small v-if="peer.latencyMs != null">{{ peer.latencyMs }} ms</small>
          </span>
        </summary>
        <dl class="info-list">
          <div>
            <dt>直连流量</dt>
            <dd>
              上传 {{ bytes(peer.directTxBytes) }} · 下载
              {{ bytes(peer.directRxBytes) }}
            </dd>
          </div>
          <div>
            <dt>中转流量</dt>
            <dd>
              上传 {{ bytes(peer.relayTxBytes) }} · 下载
              {{ bytes(peer.relayRxBytes) }}
            </dd>
          </div>
          <div>
            <dt>回退次数</dt>
            <dd>{{ peer.fallbackCount }}</dd>
          </div>
        </dl>
      </details>
    </div>
    <div v-else class="empty">
      <Network :size="26" />
      <p>
        {{
          connected
            ? "当前没有其他在线设备。"
            : "连接内网后可查看在线设备和连接方式。"
        }}
      </p>
    </div>
  </section>
</template>
