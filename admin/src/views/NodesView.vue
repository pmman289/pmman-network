<script setup lang="ts">
import { ElMessage, ElTableColumn } from 'element-plus';
import { computed, reactive, shallowRef, ref } from 'vue';
import { Search, Plus } from '@element-plus/icons-vue';
import { api } from '../api/admin';
import type { Node } from '../types';
import {
  usePage,
  useRead,
  usePagination,
  useMutation,
  confirmAction,
  formatDate,
} from '../composables/useAdmin';
import { nodeState, nodeLabel, nodeTone } from '../utils/status';
import PageHeading from '../components/PageHeading.vue';
import ListPagination from '../components/ListPagination.vue';
import NodeEnrollmentDialog from '../components/NodeEnrollmentDialog.vue';
import NodeEditor from '../components/nodes/NodeEditor.vue';
import GeositeDialog from '../components/GeositeDialog.vue';
const { data, store } = usePage<Node[]>([], api.nodes);
const filters = reactive({ query: '', status: '' });
const target = shallowRef<Node>();
const enrollmentDialog = ref(false);
const geositeDialog = ref(false);
const filtered = computed(() =>
  data.value.filter(
    (n) =>
      [n.name, n.nodeId, n.region, n.wireguardEndpoint, n.probeEndpoint]
        .join(' ')
        .toLowerCase()
        .includes(filters.query.trim().toLowerCase()) &&
      (!filters.status || nodeState(n) === filters.status),
  ),
);
const { page, size, rows } = usePagination(filtered, filters);
const { saving, run } = useMutation();
function edit(node: Node) {
  target.value = node;
}
async function cancel(node: Node) {
  if (!(await confirmAction(`取消 ${node.name} 的接入将立即作废凭据，确认取消？`))) return;
  await run(() => api.cancelEnrollment(node.nodeId), '节点接入已取消，凭据已作废');
}
const {
  data: release,
  refresh: loadRelease,
  loading: checking,
  error: releaseError,
} = useRead(api.nodeRelease);
async function updateNode(node: Node) {
  if (!node.registered || checking.value || saving.value) return;
  await loadRelease();
  if (releaseError.value) {
    ElMessage.error(releaseError.value);
    return;
  }
  if (release.value === undefined) return;
  const version = release.value?.version;
  if (!version) {
    ElMessage.warning('主控尚未发布节点资源');
    return;
  }
  if (
    !(await confirmAction(
      `将 ${node.name} 从 ${node.resourceVersion || '未上报版本'} 更新至 ${version}。节点会下载资源并重启服务，活动连接会短暂中断。确认更新？`,
    ))
  )
    return;
  await run(() => api.nodeUpdate(node.nodeId, version), '节点更新指令已下发，等待下一次心跳执行');
}

const NodeColumn = ElTableColumn<Node>;
</script>
<template>
  <PageHeading title="节点管理" description="管理物理节点、客户端接入入口和网络参数。">
    <el-button @click="geositeDialog = true">域名规则</el-button>
    <el-button type="primary" :icon="Plus" @click="enrollmentDialog = true">接入节点</el-button>
  </PageHeading>
  <el-card shadow="never">
    <div class="filter-bar">
      <el-input
        v-model="filters.query"
        :prefix-icon="Search"
        placeholder="搜索名称、ID、区域或地址"
        aria-label="搜索节点"
        clearable
      />
      <el-select v-model="filters.status" placeholder="全部状态" aria-label="节点状态" clearable>
        <el-option label="待接入" value="pending" /><el-option
          label="在线"
          value="online"
        /><el-option label="离线" value="offline" /><el-option label="已停用" value="disabled" />
      </el-select>
      <el-button @click="Object.assign(filters, { query: '', status: '' })">重置</el-button>
    </div>
    <el-table
      v-loading="store.loading && !store.updatedAt"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="nodeId"
      empty-text="暂无符合条件的节点"
      ><NodeColumn label="节点 / 区域" min-width="184">
        <template #default="{ row }"
          ><div class="cell-primary">{{ row.name }}</div>
          <div class="cell-secondary">
            {{ row.nodeId }} · {{ row.region || '未设置区域' }}
          </div></template
        >
      </NodeColumn>
      <NodeColumn label="状态" width="108"
        ><template #default="{ row }"
          ><el-tag size="small" :type="nodeTone(row)">{{ nodeLabel(row) }}</el-tag>
          <div v-if="row.pendingGatewayAddresses?.length" class="cell-secondary">
            {{ row.gatewayUpgradeRequired ? '迁移需升级' : '网关迁移中' }}
          </div>
          <div v-else-if="!row.connectable" class="cell-secondary">已关闭接入</div></template
        ></NodeColumn
      >
      <NodeColumn label="WireGuard / 物理探测地址" min-width="212">
        <template #default="{ row }"
          ><div class="mono">{{ row.wireguardEndpoint || '待上报' }}</div>
          <div class="cell-secondary">{{ row.probeEndpoint || '待上报' }}</div></template
        > </NodeColumn
      ><NodeColumn label="返回路由表" min-width="120"
        ><template #default="{ row }"
          ><code>{{ row.routeTable || '未启用' }}</code></template
        ></NodeColumn
      ><NodeColumn label="节点限速" min-width="180"
        ><template #default="{ row }">{{
          row.rateLimit?.uploadMbps || row.rateLimit?.downloadMbps
            ? `上行 ${row.rateLimit.uploadMbps || '不限'} / 下行 ${row.rateLimit.downloadMbps || '不限'} Mbps`
            : '不限速'
        }}</template></NodeColumn
      ><NodeColumn label="资源版本" min-width="140"
        ><template #default="{ row }"
          ><code>{{ row.resourceVersion || '未上报' }}</code>
          <div
            v-if="row.desiredResourceVersion && row.desiredResourceVersion !== row.resourceVersion"
            class="cell-secondary"
          >
            待更新 {{ row.desiredResourceVersion }}
          </div></template
        ></NodeColumn
      ><NodeColumn label="最后心跳" min-width="180"
        ><template #default="{ row }">{{
          row.registered ? formatDate(row.lastSeenAt) : '尚未注册'
        }}</template></NodeColumn
      ><NodeColumn label="操作" width="152" fixed="right"
        ><template #default="{ row }"
          ><el-button type="primary" link :disabled="saving || checking" @click="edit(row)"
            >配置</el-button
          ><el-button
            v-if="row.registered"
            type="warning"
            link
            :disabled="saving || checking"
            @click="updateNode(row)"
            >一键更新</el-button
          ><el-button
            v-if="!row.registered"
            type="danger"
            link
            :disabled="saving || checking"
            @click="cancel(row)"
            >取消接入</el-button
          ></template
        ></NodeColumn
      ></el-table
    ><ListPagination v-model:page="page" v-model:size="size" :total="filtered.length" />
  </el-card>
  <NodeEditor v-if="target" :key="target.nodeId" :node="target" @close="target = undefined" />
  <NodeEnrollmentDialog v-model="enrollmentDialog" />
  <GeositeDialog v-model="geositeDialog" />
</template>
