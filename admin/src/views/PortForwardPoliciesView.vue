<script setup lang="ts">
import { computed, reactive, shallowRef } from 'vue';
import { ElTableColumn } from 'element-plus';
import { Search } from '@element-plus/icons-vue';
import { policySnapshot } from '../api/resources';
import { policyStatus } from '../utils/forwarding';
import type { User } from '../types';
import { usePage, usePagination } from '../composables/useAdmin';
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
      v-loading="store.loading && !store.updatedAt"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="user.user_id"
      empty-text="暂无符合条件的普通用户"
    >
      <PolicyColumn label="用户" min-width="144"
        ><template #default="{ row }"
          ><div class="cell-primary">{{ row.user.username }}</div>
          <div class="cell-secondary">{{ row.user.enabled ? '账户正常' : '已停用' }}</div></template
        ></PolicyColumn
      >
      <PolicyColumn label="授权状态" width="132"
        ><template #default="{ row }"
          ><el-tag
            :type="
              row.status === 'enabled'
                ? 'success'
                : row.status === 'incomplete'
                  ? 'warning'
                  : 'info'
            "
            >{{ statusLabels[row.status] }}</el-tag
          ></template
        ></PolicyColumn
      >
      <PolicyColumn label="已用 / 并发额度" min-width="144">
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
      <PolicyColumn label="授权范围" min-width="220">
        <template #default="{ row }"
          ><template v-if="row.policy">
            <div v-if="row.policy.allowed_protocols.length && row.policy.allowed_families.length">
              {{ row.policy.allowed_protocols.join(' / ').toUpperCase() }} ·
              {{ row.policy.allowed_families.join(' / ').toUpperCase() }}
            </div>
            <div v-else class="muted">尚未配置</div>
            <div class="cell-secondary">
              {{ row.policy.allowed_entry_ids.length }} 个入口 ·
              {{
                row.policy.allowed_target_ports
                  ? row.policy.allowed_target_ports.length + ' 个目标端口'
                  : '全部目标端口'
              }}
            </div>
          </template></template
        >
      </PolicyColumn>
      <PolicyColumn label="操作" fixed="right" width="86"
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
