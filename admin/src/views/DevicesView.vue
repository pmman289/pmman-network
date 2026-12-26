<script setup lang="ts">
import { ElTableColumn } from 'element-plus';
import { computed, reactive, ref } from 'vue';
import { Search } from '@element-plus/icons-vue';
import { api } from '../api/admin';
import { deviceSnapshot } from '../api/resources';
import { usePage } from '../composables/useAdmin';
import { deviceLabel } from '../utils/status';
import { formatBytes } from '../utils/files';
import type { Device } from '../types';
import {
  usePagination,
  useMutation,
  confirmAction,
  formatLastActivity,
  trafficLabel,
} from '../composables/useAdmin';
import PageHeading from '../components/PageHeading.vue';
import ListPagination from '../components/ListPagination.vue';
const { data, store } = usePage({ nodes: [], devices: [] }, deviceSnapshot);
const filters = reactive({ query: '', status: '', node: '' });
const filtered = computed(() =>
  data.value.devices.filter(
    (d) =>
      `${d.username} ${d.device_id} ${d.ipv4} ${d.ipv6} ${d.entry_id ?? ''} ${d.node_id}`
        .toLowerCase()
        .includes(filters.query.trim().toLowerCase()) &&
      (!filters.status || d.status === filters.status) &&
      (!filters.node || d.node_id === filters.node),
  ),
);
const { page, size, rows } = usePagination(filtered, filters);
const { saving, run } = useMutation();
const detailId = ref('');
const detail = computed(() => data.value.devices.find((d) => d.device_id === detailId.value));
const drawer = ref(false);
function pathTraffic(device: Device, path: 'node' | 'direct' | 'relay') {
  const t = device.traffic;
  if (path === 'node') return formatBytes(t.nodeRxBytes + t.nodeTxBytes);
  if (path === 'direct') return formatBytes(t.p2pDirectRxBytes + t.p2pDirectTxBytes);
  return formatBytes(t.p2pRelayRxBytes + t.p2pRelayTxBytes);
}
async function revoke(device: Device) {
  if (saving.value || device.status !== 'active') return;
  if (
    !(await confirmAction(
      `撤销用户 ${device.username} 的此设备连接？客户端将在下一次心跳时断开，地址租约保留供再次连接。`,
    ))
  )
    return;
  await run(() => api.revoke(device.device_id), '连接已撤销，客户端将自动清理隧道');
}
function showDetail(device: Device) {
  detailId.value = device.device_id;
  drawer.value = true;
}

const DeviceColumn = ElTableColumn<Device>;
</script>
<template>
  <PageHeading title="设备与地址" description="查看设备、地址分配和连接状态" />
  <el-card shadow="never"
    ><div class="filter-bar">
      <el-input
        v-model="filters.query"
        :prefix-icon="Search"
        placeholder="搜索用户、设备、入口或 IP"
        aria-label="搜索设备"
        clearable
      /><el-select v-model="filters.status" placeholder="全部状态" aria-label="设备状态" clearable
        ><el-option label="连接中" value="active" /><el-option
          label="已撤销"
          value="revoked" /><el-option label="已释放" value="released" /></el-select
      ><el-select v-model="filters.node" placeholder="全部节点" aria-label="连接节点" clearable
        ><el-option
          v-for="node in data.nodes"
          :key="node.nodeId"
          :label="node.name"
          :value="node.nodeId" /></el-select
      ><el-button @click="Object.assign(filters, { query: '', status: '', node: '' })"
        >重置</el-button
      >
    </div>
    <el-table
      v-loading="store.loading && !store.updatedAt"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="device_id"
      empty-text="暂无符合条件的设备租约"
      ><DeviceColumn prop="username" label="用户" min-width="140" /><DeviceColumn
        label="节点 / 接入入口"
        min-width="172"
        show-overflow-tooltip
      >
        <template #default="{ row }"
          ><div>{{ row.node_id }}</div>
          <div class="cell-secondary">{{ row.entry_id || '默认入口' }}</div></template
        ></DeviceColumn
      ><DeviceColumn label="状态" width="110"
        ><template #default="{ row }"
          ><el-tag :type="row.status === 'active' ? 'success' : 'info'">{{
            deviceLabel(row.status)
          }}</el-tag></template
        ></DeviceColumn
      ><DeviceColumn label="双栈地址" min-width="190"
        ><template #default="{ row }"
          ><div class="mono">{{ row.ipv4 }}</div>
          <div class="mono">{{ row.ipv6 }}</div></template
        ></DeviceColumn
      ><DeviceColumn label="流量模式" min-width="148"
        ><template #default="{ row }"
          ><div class="cell-secondary">IPv4 · {{ trafficLabel(row.ipv4_mode) }}</div>
          <div class="cell-secondary">IPv6 · {{ trafficLabel(row.ipv6_mode) }}</div></template
        ></DeviceColumn
      ><DeviceColumn label="累计流量" min-width="220"
        ><template #default="{ row }"
          ><div class="cell-secondary">节点 {{ pathTraffic(row, 'node') }}</div>
          <div class="cell-secondary">
            P2P 直连 {{ pathTraffic(row, 'direct') }} · 中转 {{ pathTraffic(row, 'relay') }}
          </div></template
        ></DeviceColumn
      ><DeviceColumn label="最后活动" min-width="180"
        ><template #default="{ row }">{{
          formatLastActivity(row.last_seen_at)
        }}</template></DeviceColumn
      ><DeviceColumn label="操作" width="140" fixed="right"
        ><template #default="{ row }"
          ><el-button type="primary" link @click="showDetail(row)">详情</el-button
          ><el-button
            type="danger"
            link
            :disabled="row.status !== 'active' || saving"
            @click="revoke(row)"
            >撤销连接</el-button
          ></template
        ></DeviceColumn
      ></el-table
    ><ListPagination v-model:page="page" v-model:size="size" :total="filtered.length" />
  </el-card>
  <el-drawer v-model="drawer" title="设备详情" size="560px"
    ><el-descriptions v-if="detail" :column="1" border
      ><el-descriptions-item label="设备 ID"
        ><span class="break-all">{{ detail.device_id }}</span></el-descriptions-item
      ><el-descriptions-item label="用户名">{{ detail.username }}</el-descriptions-item
      ><el-descriptions-item label="连接节点">{{ detail.node_id }}</el-descriptions-item
      ><el-descriptions-item label="接入入口">{{
        detail.entry_id || '默认入口'
      }}</el-descriptions-item
      ><el-descriptions-item label="状态"
        ><el-tag :type="detail.status === 'active' ? 'success' : 'info'">{{
          deviceLabel(detail.status)
        }}</el-tag></el-descriptions-item
      ><el-descriptions-item label="IPv4">{{ detail.ipv4 }}/32</el-descriptions-item
      ><el-descriptions-item label="IPv6">{{ detail.ipv6 }}/128</el-descriptions-item
      ><el-descriptions-item label="客户端公钥"
        ><code class="break-all">{{ detail.public_key }}</code></el-descriptions-item
      ><el-descriptions-item label="配置版本">v{{ detail.config_version }}</el-descriptions-item
      ><el-descriptions-item label="最后活动">{{
        formatLastActivity(detail.last_seen_at)
      }}</el-descriptions-item
      ><el-descriptions-item label="累计流量"
        ><div>节点：{{ pathTraffic(detail, 'node') }}</div>
        <div>P2P 直连：{{ pathTraffic(detail, 'direct') }}</div>
        <div>P2P 中转：{{ pathTraffic(detail, 'relay') }}</div></el-descriptions-item
      ></el-descriptions
    ><el-empty v-else description="记录已不存在，请刷新列表" /><template #footer
      ><el-button @click="drawer = false">关闭</el-button
      ><el-button
        v-if="detail?.status === 'active'"
        type="danger"
        :loading="saving"
        @click="revoke(detail)"
        >撤销连接</el-button
      ></template
    ></el-drawer
  >
</template>
