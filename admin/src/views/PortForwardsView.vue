<script setup lang="ts">
import { computed, ref, reactive, shallowRef, onScopeDispose } from 'vue';
import { ElTableColumn } from 'element-plus';
import { Plus, Search } from '@element-plus/icons-vue';
import { api } from '../api/admin';
import { forwardSnapshot } from '../api/resources';
import type { PortForward, PortForwardEntry } from '../types';
import {
  formatDate,
  confirmAction,
  useMutation,
  usePage,
  usePagination,
} from '../composables/useAdmin';
import { formatRange, socketAddress, states } from '../utils/forwarding';
import { useTableWidth } from '../composables/useTableWidth';
import PageHeading from '../components/PageHeading.vue';
import ListPagination from '../components/ListPagination.vue';
import ForwardEntryEditor from '../components/forwarding/ForwardEntryEditor.vue';

const { section } = defineProps<{ section: 'entries' | 'allocations' }>();
const isEntries = section === 'entries';
const { compact, narrow } = useTableWidth(950, 690);
const EntryColumn = ElTableColumn<PortForwardEntry>;
const LeaseColumn = ElTableColumn<PortForward>;
const { data, store } = usePage<Awaited<ReturnType<typeof forwardSnapshot>>>(
  { nodes: [], entries: [], allocations: [] },
  () => forwardSnapshot(!isEntries),
);
const { saving, run } = useMutation();
const editing = shallowRef<PortForwardEntry | null>();
const live = ref(true);
const nodes = computed(() => data.value.nodes.filter((n) => n.registered));
const nodeById = computed(() => new Map(nodes.value.map((n) => [n.nodeId, n])));
const initial = () => ({ query: '', state: '', node: '', entry: '', protocol: '' });
const filters = reactive(initial());
const matches = (terms: (string | number | null)[]) =>
  terms.join(' ').toLowerCase().includes(filters.query.trim().toLowerCase());
const entries = computed(() =>
  data.value.entries.filter(
    (e) =>
      (!filters.node || filters.node === e.node_id) &&
      (!filters.protocol || e.protocols.some((p) => filters.protocol === p)) &&
      matches([e.name, e.entry_id, e.public_address, e.hostname]),
  ),
);
const leases = computed(() =>
  data.value.allocations.filter(
    (l) =>
      (!filters.node || filters.node === l.node_id) &&
      (!filters.entry || filters.entry === l.entry_id) &&
      (!filters.state || filters.state === l.state) &&
      (!filters.protocol || l.protocols.some((p) => p === filters.protocol)) &&
      matches([
        l.username,
        l.public_host,
        l.public_address,
        l.target_address,
        l.public_port,
        l.target_port,
        l.forward_id,
        l.device_id,
      ]),
  ),
);
const { page, size, rows: entryRows } = usePagination(entries, filters);
const { page: leasePage, size: leaseSize, rows: leaseRows } = usePagination(leases, filters);
const timer = window.setInterval(() => {
  if (
    live.value &&
    !document.hidden &&
    !store.loading &&
    !saving.value &&
    editing.value === undefined
  )
    void store.refresh();
}, 5000);
onScopeDispose(() => window.clearInterval(timer));

function tone(state: string) {
  return state === 'active'
    ? 'success'
    : state === 'error'
      ? 'danger'
      : ['released', 'expired'].includes(state)
        ? 'info'
        : 'warning';
}
function publicEndpoint(row: PortForward) {
  return socketAddress(row.public_host || row.public_address, row.public_port).split(/(?=:\d+$)/);
}
async function remove(entry: PortForwardEntry) {
  if (
    saving.value ||
    !(await confirmAction(
      `删除「${entry.name}」后，新转发将不能再使用它。现有租约需要先释放，历史标识不能复用。`,
      '删除',
    ))
  )
    return;
  await run(() => api.deletePortForwardEntry(entry.entry_id), '已删除公网入口');
}
async function revoke(row: PortForward) {
  if (
    saving.value ||
    !(await confirmAction(
      `释放 ${row.username} 的公网端口 ${row.public_port}？节点确认清理后才会重新分配。`,
      '释放',
    ))
  )
    return;
  await run(() => api.revokePortForward(row.forward_id), '已提交释放请求，等待节点确认');
}
</script>
<template>
  <PageHeading
    :title="isEntries ? '公网入口' : '转发租约'"
    :description="
      isEntries ? '管理节点公网地址、可用协议和独立端口池。' : '检查端口分配、节点应用状态与错误。'
    "
  >
    <el-switch v-model="live" active-text="每 5 秒刷新" aria-label="自动刷新" />
    <el-button
      v-if="isEntries"
      type="primary"
      :icon="Plus"
      :disabled="saving || !store.updatedAt"
      @click="editing = null"
      >新增入口</el-button
    >
  </PageHeading>
  <el-card shadow="never">
    <div class="filter-bar">
      <el-input
        v-model="filters.query"
        :prefix-icon="Search"
        clearable
        :aria-label="isEntries ? '搜索公网入口' : '搜索转发租约'"
        :placeholder="isEntries ? '搜索名称、地址或 ID' : '搜索用户、地址、端口或 ID'"
      />
      <el-select v-model="filters.node" clearable placeholder="全部节点" aria-label="筛选节点"
        ><el-option v-for="n in nodes" :key="n.nodeId" :label="n.name" :value="n.nodeId"
      /></el-select>
      <el-select v-model="filters.protocol" clearable placeholder="全部协议" aria-label="筛选协议"
        ><el-option label="TCP" value="tcp" /><el-option label="UDP" value="udp"
      /></el-select>
      <template v-if="!isEntries">
        <el-select v-model="filters.state" clearable placeholder="全部状态" aria-label="筛选状态"
          ><el-option v-for="(label, state) in states" :key="state" :label="label" :value="state"
        /></el-select>
        <el-select v-model="filters.entry" clearable placeholder="全部入口" aria-label="筛选入口"
          ><el-option
            v-for="e in data.entries"
            :key="e.entry_id"
            :label="e.name"
            :value="e.entry_id"
        /></el-select>
      </template>
      <el-button @click="Object.assign(filters, initial())">重置</el-button>
    </div>
    <template v-if="isEntries">
      <el-table
        ref="table"
        v-loading="store.loading && !store.updatedAt"
        :scrollbar-tabindex="0"
        :data="entryRows"
        row-key="entry_id"
        empty-text="暂无符合条件的公网入口"
      >
        <EntryColumn v-if="compact" type="expand" width="36">
          <template #default="{ row }">
            <el-descriptions :column="1" :label-width="68" size="small">
              <template v-if="narrow">
                <el-descriptions-item label="入口 ID">{{ row.entry_id }}</el-descriptions-item>
                <el-descriptions-item label="域名">{{
                  row.hostname || '未设置域名'
                }}</el-descriptions-item>
                <el-descriptions-item label="所属节点"
                  >{{ nodeById.get(row.node_id)?.name ?? row.node_id }} ·
                  {{ row.node_healthy ? '在线' : '离线' }}</el-descriptions-item
                >
                <el-descriptions-item label="最后心跳">{{
                  formatDate(nodeById.get(row.node_id)?.lastSeenAt)
                }}</el-descriptions-item>
              </template>
              <el-descriptions-item label="协议">{{
                row.protocols.join(' / ').toUpperCase()
              }}</el-descriptions-item>
              <el-descriptions-item label="端口范围">{{
                row.port_ranges.map(formatRange).join(', ')
              }}</el-descriptions-item>
              <el-descriptions-item label="端口资源"
                >{{ row.allocated_ports }} / {{ row.total_ports }} 已分配，剩余
                {{ row.available_ports }}</el-descriptions-item
              >
            </el-descriptions>
          </template>
        </EntryColumn>
        <EntryColumn label="入口" :min-width="narrow ? 110 : 138">
          <template #default="{ row }"
            ><div class="cell-primary">{{ row.name }}</div>
            <div v-if="narrow" class="cell-secondary">
              <el-tag :type="row.enabled ? 'success' : 'info'" size="small">{{
                row.enabled ? '启用' : '停用'
              }}</el-tag>
              {{ row.public_address }}
            </div>
            <div v-else>
              <el-text truncated size="small" type="info">{{ row.entry_id }}</el-text>
            </div></template
          >
        </EntryColumn>
        <EntryColumn v-if="!narrow" label="公网地址 / 域名" min-width="154">
          <template #default="{ row }"
            ><div class="mono">{{ row.public_address }}</div>
            <div class="cell-secondary">{{ row.hostname || '未设置域名' }}</div></template
          >
        </EntryColumn>
        <EntryColumn v-if="!narrow" label="所属节点 / 最后心跳" min-width="154">
          <template #default="{ row }"
            >{{ nodeById.get(row.node_id)?.name ?? row.node_id }} ·
            {{ row.node_healthy ? '在线' : '离线' }}
            <div class="cell-secondary">
              {{ formatDate(nodeById.get(row.node_id)?.lastSeenAt) }}
            </div></template
          >
        </EntryColumn>
        <EntryColumn v-if="!compact" label="协议 / 端口范围" min-width="138">
          <template #default="{ row }"
            >{{ row.protocols.join(' / ').toUpperCase() }}
            <div>
              <el-text :line-clamp="2" size="small" type="info">
                {{ row.port_ranges.map(formatRange).join(', ') }}
              </el-text>
            </div></template
          >
        </EntryColumn>
        <EntryColumn v-if="!compact" label="端口资源" min-width="160">
          <template #default="{ row }"
            >{{ row.allocated_ports }} / {{ row.total_ports }} 已分配
            <div class="cell-secondary">剩余 {{ row.available_ports }}</div>
            <el-progress
              :percentage="
                row.total_ports
                  ? Math.min(100, Math.round((row.allocated_ports * 100) / row.total_ports))
                  : 0
              "
              :show-text="false"
              :aria-label="row.name + ' 端口使用率'"
          /></template>
        </EntryColumn>
        <EntryColumn v-if="!narrow" label="状态" width="76"
          ><template #default="{ row }"
            ><el-tag :type="row.enabled ? 'success' : 'info'" size="small">{{
              row.enabled ? '启用' : '停用'
            }}</el-tag></template
          ></EntryColumn
        >
        <EntryColumn label="操作" width="104" :fixed="narrow ? false : 'right'"
          ><template #default="{ row }"
            ><el-button link type="primary" :disabled="saving" @click="editing = row"
              >编辑</el-button
            ><el-button link type="danger" :disabled="saving" @click="remove(row)"
              >删除</el-button
            ></template
          ></EntryColumn
        >
      </el-table>
      <ListPagination v-model:page="page" v-model:size="size" :total="entries.length" />
    </template>
    <template v-else>
      <el-table
        ref="table"
        v-loading="store.loading && !store.updatedAt"
        :scrollbar-tabindex="0"
        :data="leaseRows"
        row-key="forward_id"
        empty-text="暂无符合条件的转发租约"
      >
        <LeaseColumn v-if="compact" type="expand" width="36">
          <template #default="{ row }">
            <el-descriptions :column="1" :label-width="76" size="small">
              <template v-if="narrow">
                <el-descriptions-item label="入口 ID">{{ row.entry_id }}</el-descriptions-item>
                <el-descriptions-item label="设备 ID">{{ row.device_id }}</el-descriptions-item>
                <el-descriptions-item label="目标地址"
                  ><code>{{
                    socketAddress(row.target_address, row.target_port)
                  }}</code></el-descriptions-item
                >
                <el-descriptions-item label="所属节点">{{
                  nodeById.get(row.node_id)?.name ?? row.node_id
                }}</el-descriptions-item>
                <el-descriptions-item v-if="row.error_message" label="错误信息">{{
                  row.error_message
                }}</el-descriptions-item>
              </template>
              <el-descriptions-item label="创建时间">{{
                formatDate(row.created_at)
              }}</el-descriptions-item>
              <el-descriptions-item label="更新时间">{{
                formatDate(row.updated_at)
              }}</el-descriptions-item>
              <el-descriptions-item label="节点最后心跳">{{
                formatDate(nodeById.get(row.node_id)?.lastSeenAt)
              }}</el-descriptions-item>
            </el-descriptions>
          </template>
        </LeaseColumn>
        <LeaseColumn label="公网入口" :min-width="narrow ? 136 : 194">
          <template #default="{ row }"
            ><div class="mono">
              <template v-for="(part, i) in publicEndpoint(row)" :key="i"
                ><wbr v-if="i" />{{ part }}</template
              >
            </div>
            <div v-if="narrow" class="cell-secondary">
              <el-tag size="small" :type="tone(row.state)">{{
                states[row.state] ?? row.state
              }}</el-tag>
              {{ row.protocols.join(' / ').toUpperCase() }} · {{ row.username }}
            </div>
            <div v-else>
              <el-text size="small" type="info" truncated>
                {{ row.protocols.join(' / ').toUpperCase() }} · {{ row.entry_id }}
              </el-text>
            </div></template
          >
        </LeaseColumn>
        <LeaseColumn v-if="!narrow" label="用户 / 设备" min-width="136">
          <template #default="{ row }"
            ><div class="cell-primary">
              <el-text truncated>{{ row.username }}</el-text>
            </div>
            <div>
              <el-text size="small" type="info" truncated>{{ row.device_id }}</el-text>
            </div></template
          >
        </LeaseColumn>
        <LeaseColumn v-if="!narrow" label="目标地址" min-width="146">
          <template #default="{ row }"
            ><div class="mono">{{ socketAddress(row.target_address, row.target_port) }}</div>
            <div class="cell-secondary">
              {{ nodeById.get(row.node_id)?.name ?? row.node_id }}
            </div></template
          >
        </LeaseColumn>
        <LeaseColumn v-if="!narrow" label="状态" min-width="100">
          <template #default="{ row }"
            ><el-tag :type="tone(row.state)">{{ states[row.state] ?? row.state }}</el-tag>
            <div v-if="row.error_message" class="cell-secondary">
              {{ row.error_message }}
            </div></template
          >
        </LeaseColumn>
        <LeaseColumn v-if="!compact" label="创建 / 更新" min-width="160"
          ><template #default="{ row }"
            >{{ formatDate(row.created_at) }}
            <div class="cell-secondary">{{ formatDate(row.updated_at) }}</div></template
          ></LeaseColumn
        >
        <LeaseColumn v-if="!compact" label="节点最后心跳" min-width="136"
          ><template #default="{ row }">{{
            formatDate(nodeById.get(row.node_id)?.lastSeenAt)
          }}</template></LeaseColumn
        >
        <LeaseColumn label="操作" width="72" :fixed="narrow ? false : 'right'">
          <template #default="{ row }"
            ><el-button
              v-if="!['releasing', 'released', 'expired'].includes(row.state)"
              link
              type="danger"
              :disabled="saving"
              @click="revoke(row)"
              >释放</el-button
            ><span v-else>—</span></template
          >
        </LeaseColumn>
      </el-table>
      <ListPagination v-model:page="leasePage" v-model:size="leaseSize" :total="leases.length" />
    </template>
  </el-card>
  <ForwardEntryEditor
    v-if="editing !== undefined"
    :entry="editing"
    :entries="data.entries"
    :nodes="nodes"
    @close="editing = undefined"
  />
</template>
