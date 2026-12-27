<script setup lang="ts">
import { computed, ref } from "vue";
import { Copy, LoaderCircle, Upload } from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { useCopy } from "../composables/useCopy";
import { bytes, displayAddress, latency, rateLimit } from "../utils/network";
import { p2pSummary, redact } from "../utils/presentation";
import { modeLabels } from "../types/client";
import { APP_VERSION } from "../version";
import ClientDialog from "./ClientDialog.vue";
import AddressText from "./AddressText.vue";
import StatusNotice from "./StatusNotice.vue";

const {
  status,
  connected,
  busy,
  operation,
  connectionLabel,
  nodeLabel,
  selectedNode,
  lastError,
  panel,
  uploadDiagnostics,
  unavailable,
} = useClient();
const { copy, feedback } = useCopy();
const uploading = computed(() => operation.value === "upload_diagnostics");
const uploadFailed = ref(false);
const showAdvanced = ref(false);
const showRaw = ref(false);
function toggle(event: Event, raw = false) {
  const open = (event.currentTarget as HTMLDetailsElement).open;
  if (raw) showRaw.value = open;
  else {
    showAdvanced.value = open;
    if (!open) showRaw.value = false;
  }
}
const dns = computed(() => {
  if (!connected.value) return "连接后显示 DNS 配置";
  if (status.value.dnsSplitEnabled)
    return "国内域名由本机解析，海外与未分类域名由节点解析。";
  if (status.value.nodeDnsServers.length) return "节点 DNS";
  return status.value.dnsServers.length ? "系统 DNS" : "未检测到可用 DNS";
});
const traffic = computed(() => {
  const t = status.value.trafficStats;
  return t
    ? [
        { path: "节点", up: t.nodeTxBytes, down: t.nodeRxBytes },
        { path: "P2P 直连", up: t.p2pDirectTxBytes, down: t.p2pDirectRxBytes },
        { path: "P2P 中转", up: t.p2pRelayTxBytes, down: t.p2pRelayRxBytes },
      ]
    : [];
});
const diagnosticText = computed(() => {
  const s = status.value;
  return JSON.stringify(
    {
      product: "Pmman Network",
      version: APP_VERSION,
      state: s.state,
      node: s.selectedNodeName,
      entryId: selectedNode.value?.entryId,
      physicalNodeId: selectedNode.value?.physicalNodeId,
      probeMode: selectedNode.value?.probeMode,
      latencyMs: selectedNode.value?.latencyMs,
      deviceId: s.deviceId,
      ipv4: s.ipv4,
      ipv6: s.ipv6,
      ipv4Mode: s.ipv4Mode,
      ipv6Mode: s.ipv6Mode,
      allowedIps: s.allowedIps,
      splitRouteSource: s.splitRouteSource,
      splitRouteVersion: s.splitRouteVersion,
      splitRouteSnapshot: s.splitRouteSnapshot,
      splitIpv4PrefixCount: s.splitIpv4PrefixCount,
      splitIpv6PrefixCount: s.splitIpv6PrefixCount,
      splitRouteInstallMs: s.splitRouteInstallMs,
      nodeDns: s.nodeDnsServers,
      dns: s.dnsServers,
      dnsSplitEnabled: s.dnsSplitEnabled,
      p2pEnabled: s.p2pEnabled,
      serviceMessage: redact(unavailable.value || s.message),
      p2pMessage: redact(s.p2pMessage),
      portForwardMessage: redact(s.portForwardMessage),
      firewallWarning: redact(s.portForwardFirewallWarning),
      updateMessage: redact(s.clientUpdate.message),
      lastError: redact(lastError.value),
      capturedAt: new Date().toISOString(),
    },
    null,
    2,
  );
});
async function report() {
  uploadFailed.value = false;
  uploadFailed.value = !(await uploadDiagnostics());
}
</script>

<template>
  <ClientDialog
    title="连接详情"
    close-label="关闭连接详情"
    wide
    :pending="uploading"
  >
    <dl class="info-list">
      <div>
        <dt>连接状态</dt>
        <dd>
          {{ connectionLabel
          }}{{ connected && !unavailable ? " · WireGuard" : "" }}
        </dd>
      </div>
      <div>
        <dt>连接节点</dt>
        <dd>{{ nodeLabel }}</dd>
      </div>
      <div>
        <dt>所属物理节点</dt>
        <dd class="mono">{{ selectedNode?.physicalNodeId || "—" }}</dd>
      </div>
      <div>
        <dt>实际接入地址</dt>
        <dd class="mono">{{ selectedNode?.wireguardEndpoint || "—" }}</dd>
      </div>
      <div>
        <dt>节点探测延迟</dt>
        <dd>
          {{
            selectedNode
              ? `${latency(selectedNode)} · ${selectedNode.probeMode.toUpperCase()}`
              : "尚未探测"
          }}
        </dd>
      </div>
      <div>
        <dt>节点限速</dt>
        <dd>
          {{
            rateLimit(
              connected
                ? status.nodeRateLimit
                : (selectedNode?.rateLimit ?? null),
            )
          }}
        </dd>
      </div>
      <div>
        <dt>IPv4 地址</dt>
        <dd>
          <AddressText :address="displayAddress(status.ipv4) || '—'" /> ·
          {{ modeLabels[status.ipv4Mode] }}
        </dd>
      </div>
      <div>
        <dt>IPv6 地址</dt>
        <dd>
          <AddressText :address="displayAddress(status.ipv6) || '—'" /> ·
          {{ modeLabels[status.ipv6Mode] }}
        </dd>
      </div>
      <div>
        <dt>DNS</dt>
        <dd>{{ dns }}</dd>
      </div>
      <div>
        <dt>设备互联</dt>
        <dd>
          {{ p2pSummary(status.p2pMessage, status.p2pEnabled, connected) }}
        </dd>
      </div>
    </dl>
    <table v-if="traffic.length" class="usage">
      <caption>
        流量统计
      </caption>
      <thead>
        <tr>
          <th scope="col">路径</th>
          <th scope="col">上传</th>
          <th scope="col">下载</th>
          <th scope="col">合计</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="item in traffic" :key="item.path">
          <th scope="row">{{ item.path }}</th>
          <td>{{ bytes(item.up) }}</td>
          <td>{{ bytes(item.down) }}</td>
          <td>{{ bytes(item.up + item.down) }}</td>
        </tr>
      </tbody>
    </table>
    <details class="diagnostics" @toggle="toggle($event)">
      <summary>高级诊断</summary>
      <template v-if="showAdvanced">
        <h3>WireGuard AllowedIPs</h3>
        <pre tabindex="0">{{
          status.allowedIps.length
            ? status.allowedIps.join("\n")
            : "连接后显示生效路由"
        }}</pre>
        <template v-if="status.splitRouteSource">
          <h3>客户端分流规则</h3>
          <p>
            {{ status.splitRouteSource }} ·
            {{ status.splitRouteVersion || "—" }} · 快照
            {{ status.splitRouteSnapshot || "—" }}
          </p>
          <p>
            IPv4 {{ status.splitIpv4PrefixCount }} 条 · IPv6
            {{ status.splitIpv6PrefixCount }} 条 · 安装
            {{ status.splitRouteInstallMs }} ms
          </p>
        </template>
        <h3>DNS 分流</h3>
        <p>{{ dns }}</p>
        <p>节点 DNS {{ status.nodeDnsServers.join(" · ") || "—" }}</p>
        <p>解析器 {{ status.dnsServers.join(" · ") || "—" }}</p>
        <h3>服务状态</h3>
        <p>{{ redact(unavailable || status.message) }}</p>
        <h3>设备互联</h3>
        <p>{{ redact(status.p2pMessage) || "—" }}</p>
        <h3>最近错误</h3>
        <p>{{ redact(lastError) || "无" }}</p>
        <details class="raw" @toggle="toggle($event, true)">
          <summary>查看可复制的诊断信息</summary>
          <pre v-if="showRaw" tabindex="0">{{ diagnosticText }}</pre>
        </details>
        <h3>诊断日志</h3>
        <p>向主控上报最近日志，服务会过滤凭据。可将报告编号提供给维护人员。</p>
        <button class="button" :disabled="busy" @click="report">
          <LoaderCircle v-if="uploading" class="spin" :size="16" /><Upload
            v-else
            :size="16"
          />
          {{ uploading ? "正在上报…" : "上报诊断日志" }}
        </button>
        <StatusNotice
          v-if="
            !uploading &&
            (uploadFailed || status.diagnosticUploadState === 'error')
          "
          :text="
            lastError ||
            status.diagnosticUploadMessage ||
            '日志上报失败，请稍后重试。'
          "
        />
        <p
          v-else-if="!uploading && status.diagnosticUploadState === 'uploaded'"
          role="status"
        >
          {{
            status.diagnosticUploadMessage ||
            `报告编号 ${status.diagnosticUploadId}`
          }}
        </p>
      </template>
    </details>
    <template #footer>
      <span v-if="feedback" class="feedback grow" role="status">{{
        feedback
      }}</span>
      <button class="button" @click="copy(diagnosticText, '诊断信息')">
        <Copy :size="15" />复制诊断信息
      </button>
      <button class="button" :disabled="uploading" @click="panel = null">
        关闭
      </button>
    </template>
  </ClientDialog>
</template>
