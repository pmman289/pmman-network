<script setup lang="ts">
import { computed, reactive, shallowRef } from 'vue';
import { ElTableColumn } from 'element-plus';
import { Search } from '@element-plus/icons-vue';
import { policySnapshot } from '../api/resources';
import { policyStatus } from '../utils/forwarding';
import type { PortForwardPolicy, User } from '../types';
import { usePage, usePagination } from '../composables/useAdmin';
import { useTableWidth } from '../composables/useTableWidth';
import PageHeading from '../components/PageHeading.vue';
import ListPagination from '../components/ListPagination.vue';
import PolicyEditor from '../components/forwarding/PolicyEditor.vue';
const { data, store } = usePage<Awaited<ReturnType<typeof policySnapshot>> | null>(
  null,
  policySnapshot,
);
const editing = shallowRef<User>();
const filters = reactive({ query: '', state: '' });
const statusLabels = {
  enabled: '已启用',
  disabled: '未启用',
  incomplete: '配置不完整',
  unknown: '未读取',
};
const { compact, narrow } = useTableWidth(680, 510);
function statusTone(status: keyof typeof statusLabels) {
  return status === 'enabled' ? 'success' : status === 'incomplete' ? 'warning' : 'info';
}
function scopeLines(policy: PortForwardPolicy) {
  const network =
    policy.allowed_protocols.length && policy.allowed_families.length
      ? [policy.allowed_protocols, policy.allowed_families]
          .map((items) => items.join(' / ').toUpperCase())
          .join(' · ')
      : '尚未配置';
  const targets = policy.allowed_target_ports
    ? policy.allowed_target_ports.length + ' 个目标端口'
    : '全部目标端口';
  return [network, `${policy.allowed_entry_ids.length} 个入口 · ${targets}`];
}
const members = computed(() => {
  const snapshot = data.value;
  if (!snapshot) return [];
  const byId = new Map(snapshot.entries.map((e) => [e.entry_id, e]));
  return snapshot.members.map((user) => {
    const policy = snapshot.policies.get(user.user_id);
    return {
      user,
      policy,
      active: snapshot.active.get(user.user_id) ?? 0,
      status: policyStatus(policy, byId),
    };
  });
});
const PolicyColumn = ElTableColumn<(typeof members.value)[number]>;
const enabled = computed(() => members.value.filter((row) => row.status === 'enabled').length);
const incomplete = computed(
  () => members.value.filter((row) => row.status === 'incomplete').length,
);
const filtered = computed(() =>
  members.value.filter(
    (row) =>
      (!filters.state || filters.state === row.status) &&
      row.user.username.toLowerCase().includes(filters.query.trim().toLowerCase()),
  ),
);
const { page, size, rows } = usePagination(filtered, filters);
</script>
<template>
  <PageHeading title="端口转发授权" description="按用户设置公网入口、协议、目标端口和并发额度。" />
  <el-card shadow="never">
    <div v-if="data" class="policy-overview">
      <span
        >授权已启用 <b>{{ enabled }}</b></span
      ><span
        >待完善 <b>{{ incomplete }}</b></span
      >
      <span
        >健康入口
        <b
          >{{ data.entries.filter((e) => e.enabled && e.node_healthy).length }} /
          {{ data.entries.length }}</b
        ></span
      >
      <span
        >在线设备 <b>{{ data.online }}</b></span
      >
    </div>
    <div class="filter-bar">
      <el-input
        v-model="filters.query"
        :prefix-icon="Search"
        clearable
        aria-label="搜索用户名"
        placeholder="搜索用户名"
      />
      <el-select v-model="filters.state" aria-label="策略状态" clearable placeholder="全部状态">
        <el-option v-for="(label, key) in statusLabels" :key="key" :value="key" :label="label" />
      </el-select>
      <el-button @click="Object.assign(filters, { query: '', state: '' })">重置</el-button>
    </div>
    <el-table
      ref="table"
      v-loading="store.loading && !store.updatedAt"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="user.user_id"
      empty-text="暂无符合条件的普通用户"
    >
      <PolicyColumn v-if="compact" type="expand" width="36">
        <template #default="{ row }">
          <el-descriptions :column="1" :label-width="68" size="small">
            <el-descriptions-item v-if="narrow && row.policy" label="并发额度">
              已用 {{ row.active }} / {{ row.policy.max_active_forwards }}
            </el-descriptions-item>
            <el-descriptions-item label="授权范围">
              {{ row.policy ? scopeLines(row.policy).join('，') : '未读取' }}
            </el-descriptions-item>
          </el-descriptions>
        </template>
      </PolicyColumn>
      <PolicyColumn label="用户" min-width="144">
        <template #default="{ row }">
          <div class="cell-primary">{{ row.user.username }}</div>
          <div class="cell-secondary">
            <el-tag v-if="narrow" :type="statusTone(row.status)" size="small">{{
              statusLabels[row.status]
            }}</el-tag>
            {{ row.user.enabled ? '账户正常' : '已停用' }}
          </div>
        </template>
      </PolicyColumn>
      <PolicyColumn v-if="!narrow" label="授权状态" width="112">
        <template #default="{ row }">
          <el-tag :type="statusTone(row.status)">{{ statusLabels[row.status] }}</el-tag>
        </template>
      </PolicyColumn>
      <PolicyColumn v-if="!narrow" label="已用 / 并发额度" min-width="132">
        <template #default="{ row }"
          ><template v-if="row.policy">
            {{ row.active }} / {{ row.policy.max_active_forwards }}
            <el-progress
              :percentage="
                row.policy.max_active_forwards
                  ? Math.min(100, Math.round((100 * row.active) / row.policy.max_active_forwards))
                  : 0
              "
              :show-text="false"
              :aria-label="row.user.username + ' 并发额度使用率'"
            /> </template
        ></template>
      </PolicyColumn>
      <PolicyColumn v-if="!compact" label="授权范围" min-width="210">
        <template #default="{ row }"
          ><template v-if="row.policy">
            <div
              v-for="(line, i) in scopeLines(row.policy)"
              :key="i"
              :class="{ 'cell-secondary': i }"
            >
              {{ line }}
            </div>
          </template></template
        >
      </PolicyColumn>
      <PolicyColumn label="操作" :fixed="narrow ? false : 'right'" width="80"
        ><template #default="{ row }"
          ><el-button link type="primary" @click="editing = row.user">配置</el-button></template
        ></PolicyColumn
      >
    </el-table>
    <ListPagination v-model:page="page" v-model:size="size" :total="filtered.length" />
  </el-card>
  <PolicyEditor v-if="editing" :user="editing" @close="editing = undefined" />
</template>
<style scoped>
.policy-overview {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 12px 32px;
  color: var(--muted);
  padding-bottom: 16px;
  border-bottom: 1px solid var(--line);
  margin-bottom: 18px;
}
.policy-overview b {
  font-size: 17px;
  color: var(--ink);
  margin-left: 6px;
}
</style>
