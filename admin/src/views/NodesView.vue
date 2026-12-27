<script setup lang="ts">
import { ElMessage, ElTableColumn } from 'element-plus';
import { computed, reactive, shallowRef, ref } from 'vue';
import { Connection, Search, Plus } from '@element-plus/icons-vue';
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
import RowIdentity from '../components/RowIdentity.vue';
import { useTableWidth } from '../composables/useTableWidth';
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

function accessNote(node: Node) {
  if (node.pendingGatewayAddresses?.length)
    return node.gatewayUpgradeRequired ? '迁移需升级' : '网关迁移中';
  return node.connectable ? '' : '已关闭接入';
}
function rateLimits({ rateLimit }: Node) {
  if (!rateLimit?.uploadMbps && !rateLimit?.downloadMbps) return ['不限速'];
  const rate = (mbps: number) => (mbps ? `${mbps} Mbps` : '不限');
  return [`上行 ${rate(rateLimit.uploadMbps)}`, `下行 ${rate(rateLimit.downloadMbps)}`];
}

const { width, compact, narrow } = useTableWidth(1048, 760);
const inlineStatus = computed(() => width.value < 450);
const showHeartbeat = computed(() => width.value >= 574);
const showVersion = computed(() => width.value >= 870);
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
      ref="table"
      v-loading="store.loading && !store.updatedAt"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="nodeId"
      empty-text="暂无符合条件的节点"
    >
      <NodeColumn v-if="compact" type="expand" width="36">
        <template #default="{ row }">
          <el-descriptions :column="1" :label-width="76" size="small">
            <el-descriptions-item v-if="inlineStatus" label="节点 ID">{{
              row.nodeId
            }}</el-descriptions-item>
            <el-descriptions-item v-if="narrow" label="WireGuard">
              <code>{{ row.wireguardEndpoint || '待上报' }}</code>
            </el-descriptions-item>
            <el-descriptions-item v-if="narrow" label="物理探测地址">
              <code>{{ row.probeEndpoint || '待上报' }}</code>
            </el-descriptions-item>
            <el-descriptions-item label="返回路由表">{{
              row.routeTable || '未启用'
            }}</el-descriptions-item>
            <el-descriptions-item label="节点限速">{{
              rateLimits(row).join('，')
            }}</el-descriptions-item>
            <el-descriptions-item v-if="!showVersion" label="资源版本">
              {{ row.resourceVersion || '未上报' }}
              <span
                v-if="
                  row.desiredResourceVersion && row.desiredResourceVersion !== row.resourceVersion
                "
              >
                待更新 {{ row.desiredResourceVersion }}
              </span>
            </el-descriptions-item>
            <el-descriptions-item v-if="!showHeartbeat" label="最后心跳">
              {{ row.registered ? formatDate(row.lastSeenAt) : '尚未注册' }}
            </el-descriptions-item>
          </el-descriptions>
        </template>
      </NodeColumn>
      <NodeColumn label="节点 / 区域" :min-width="inlineStatus ? 88 : 170">
        <template #default="{ row }">
          <RowIdentity :name="row.name" :icon="Connection">
            <el-tag v-if="inlineStatus" size="small" :type="nodeTone(row)">{{
              nodeLabel(row)
            }}</el-tag>
            <span v-else>{{ row.nodeId }}</span>
            <span>{{ row.region || '未设置区域' }}</span>
            <span v-if="inlineStatus && accessNote(row)">{{ accessNote(row) }}</span>
          </RowIdentity>
        </template>
      </NodeColumn>
      <NodeColumn v-if="!inlineStatus" label="状态" width="105">
        <template #default="{ row }">
          <el-tag :type="nodeTone(row)">{{ nodeLabel(row) }}</el-tag>
          <div v-if="accessNote(row)" class="cell-secondary">{{ accessNote(row) }}</div>
        </template>
      </NodeColumn>
      <NodeColumn v-if="!narrow" label="WireGuard / 物理探测地址" min-width="184">
        <template #default="{ row }">
          <div class="mono">{{ row.wireguardEndpoint || '待上报' }}</div>
          <div class="cell-secondary mono">{{ row.probeEndpoint || '待上报' }}</div>
        </template>
      </NodeColumn>
      <NodeColumn v-if="!compact" label="返回路由表" min-width="100">
        <template #default="{ row }">
          <code>{{ row.routeTable || '未启用' }}</code>
        </template>
      </NodeColumn>
      <NodeColumn v-if="!compact" label="节点限速" min-width="116">
        <template #default="{ row }">
          <div v-for="limit in rateLimits(row)" :key="limit">{{ limit }}</div>
        </template>
      </NodeColumn>
      <NodeColumn v-if="showVersion" label="资源版本" min-width="114">
        <template #default="{ row }">
          <code>{{ row.resourceVersion || '未上报' }}</code>
          <div
            v-if="row.desiredResourceVersion && row.desiredResourceVersion !== row.resourceVersion"
            class="cell-secondary"
          >
            待更新 {{ row.desiredResourceVersion }}
          </div>
        </template>
      </NodeColumn>
      <NodeColumn v-if="showHeartbeat" label="最后心跳" min-width="120">
        <template #default="{ row }">
          {{ row.registered ? formatDate(row.lastSeenAt) : '尚未注册' }}
        </template>
      </NodeColumn>
      <NodeColumn
        label="操作"
        :width="inlineStatus ? 124 : 136"
        :fixed="inlineStatus ? false : 'right'"
      >
        <template #default="{ row }">
          <el-button type="primary" link :disabled="saving || checking" @click="edit(row)"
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
          >
        </template>
      </NodeColumn>
    </el-table>
    <ListPagination v-model:page="page" v-model:size="size" :total="filtered.length" />
  </el-card>
  <NodeEditor v-if="target" :key="target.nodeId" :node="target" @close="target = undefined" />
  <NodeEnrollmentDialog v-model="enrollmentDialog" />
  <GeositeDialog v-model="geositeDialog" />
</template>
