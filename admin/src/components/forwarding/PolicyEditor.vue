<script setup lang="ts">
import { computed, ref } from 'vue';
import { ElTableColumn } from 'element-plus';
import { Search } from '@element-plus/icons-vue';
import { api } from '../../api/admin';
import type { User, PortForwardEntry, PortForwardPolicy } from '../../types';
import { useRead, useMutation, confirmAction, messageOf } from '../../composables/useAdmin';
import { parsePorts, policyDraft, validateForwardPolicy } from '../../utils/forwarding';
const { user } = defineProps<{ user: User }>();
const emit = defineEmits<{ close: [] }>();
const EntryColumn = ElTableColumn<PortForwardEntry>;
const { saving, run, failure } = useMutation();
const { data, loading, error, refresh } = useRead(async () => {
  const [policy, entries] = await Promise.all([
    api.portForwardPolicy(user),
    api.portForwardEntries(),
  ]);
  return { policy, entries };
});
const draft = ref<PortForwardPolicy>();
const query = ref('');
const family = ref('');
const restricted = ref(false);
const ports = ref('');
async function load() {
  await refresh();
  if (!data.value || error.value) return;
  draft.value = policyDraft(data.value.policy);
  restricted.value = draft.value.allowed_target_ports !== null;
  ports.value = draft.value.allowed_target_ports?.join(', ') ?? '';
}
void load();
const entries = computed(() => data.value?.entries ?? []);
const byId = computed(() => new Map(entries.value.map((entry) => [entry.entry_id, entry])));
const filtered = computed(() =>
  entries.value.filter(
    (entry) =>
      (!family.value || entry.family === family.value) &&
      [entry.name, entry.entry_id, entry.public_address, entry.hostname]
        .join(' ')
        .toLowerCase()
        .includes(query.value.trim().toLowerCase()),
  ),
);
const visibleIds = computed(() => filtered.value.filter((e) => e.enabled).map((e) => e.entry_id));
const selectedCount = computed(
  () => visibleIds.value.filter((id) => draft.value?.allowed_entry_ids.includes(id)).length,
);
function updateSelection(ids: string[], checked: boolean) {
  if (!draft.value || saving.value) return;
  const selected = new Set(draft.value.allowed_entry_ids);
  for (const id of ids) {
    if (checked) selected.add(id);
    else selected.delete(id);
  }
  draft.value.allowed_entry_ids = [...selected];
}
async function save() {
  if (!draft.value || saving.value) return;
  const policy = { ...draft.value };
  try {
    policy.allowed_target_ports = restricted.value ? parsePorts(ports.value, true) : null;
  } catch (cause) {
    failure.value = messageOf(cause);
    return;
  }
  failure.value = validateForwardPolicy(policy, entries.value);
  if (failure.value) return;
  if (
    !(await confirmAction(
      `保存 ${user.username} 的转发授权？收紧授权会阻止新的申请，并可能释放不符合策略的租约。`,
    ))
  )
    return;
  await run(
    () => api.savePortForwardPolicy(user, policy),
    '转发策略已保存',
    () => emit('close'),
  );
}
</script>
<template>
  <el-drawer
    :model-value="true"
    :title="`转发授权 · ${user.username}`"
    size="660px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    @close="emit('close')"
  >
    <el-skeleton v-if="loading" :rows="8" animated />
    <template v-else-if="error">
      <el-alert :title="error" type="error" :closable="false" />
      <el-button @click="load">重新读取</el-button>
    </template>
    <el-form v-if="draft" label-position="top" :disabled="saving" @submit.prevent="save">
      <div class="form-grid">
        <el-form-item label="允许端口转发"
          ><el-switch v-model="draft.enabled" active-text="启用"
        /></el-form-item>
        <el-form-item label="最大同时转发数" required
          ><el-input-number v-model="draft.max_active_forwards" :min="0" :max="1024" :precision="0"
        /></el-form-item>
      </div>
      <p class="muted">
        TCP 与 UDP
        共用公网端口时只计一个额度。异常或释放中的租约仍占用额度，直到节点确认清理。额度为 0
        时无法申请。
      </p>
      <el-divider />
      <div class="form-grid">
        <el-form-item label="允许协议" required
          ><el-checkbox-group v-model="draft.allowed_protocols"
            ><el-checkbox value="tcp">TCP</el-checkbox
            ><el-checkbox value="udp">UDP</el-checkbox></el-checkbox-group
          ></el-form-item
        >
        <el-form-item label="允许地址族" required
          ><el-checkbox-group v-model="draft.allowed_families"
            ><el-checkbox value="ipv4">IPv4</el-checkbox
            ><el-checkbox value="ipv6">IPv6</el-checkbox></el-checkbox-group
          ></el-form-item
        >
      </div>
      <h3>公网入口 · 已选 {{ draft.allowed_entry_ids.length }} 个</h3>
      <div class="filter-bar entry-search">
        <el-input
          v-model="query"
          :prefix-icon="Search"
          clearable
          aria-label="搜索可用入口"
          placeholder="搜索名称、ID 或地址"
        />
        <el-select v-model="family" aria-label="入口地址族" clearable placeholder="全部地址族">
          <el-option label="IPv4" value="ipv4" /><el-option label="IPv6" value="ipv6" />
        </el-select>
      </div>
      <el-checkbox
        :disabled="!visibleIds.length"
        :model-value="visibleIds.length > 0 && selectedCount === visibleIds.length"
        :indeterminate="!!selectedCount && selectedCount < visibleIds.length"
        @change="updateSelection(visibleIds, !!$event)"
        >选择当前结果中已启用的入口</el-checkbox
      >
      <el-table
        :scrollbar-tabindex="0"
        :data="filtered"
        max-height="280"
        row-key="entry_id"
        empty-text="暂无匹配入口"
      >
        <EntryColumn width="48">
          <template #default="{ row }"
            ><el-checkbox
              :aria-label="'选择 ' + row.name"
              :disabled="!row.enabled && !draft.allowed_entry_ids.includes(row.entry_id)"
              :model-value="draft.allowed_entry_ids.includes(row.entry_id)"
              @change="updateSelection([row.entry_id], !!$event)"
          /></template>
        </EntryColumn>
        <EntryColumn label="入口 / 地址族" min-width="170"
          ><template #default="{ row }"
            ><div class="cell-primary">{{ row.name }}</div>
            <div class="cell-secondary">
              {{ row.hostname || row.public_address }} · {{ row.family.toUpperCase() }}
            </div></template
          ></EntryColumn
        >
        <EntryColumn label="可用 / 总量" width="125"
          ><template #default="{ row }"
            >{{ row.available_ports }} / {{ row.total_ports }}</template
          ></EntryColumn
        >
        <EntryColumn label="状态" width="94"
          ><template #default="{ row }">{{
            !row.enabled ? '已停用' : row.node_healthy ? '在线' : '节点离线'
          }}</template></EntryColumn
        >
      </el-table>
      <div class="tag-group selected-entries">
        <el-tag
          v-for="id in draft.allowed_entry_ids"
          :key="id"
          :type="byId.get(id)?.enabled ? 'primary' : 'warning'"
          :closable="!saving"
          @close="updateSelection([id], false)"
          >{{ byId.get(id)?.name ?? '失效入口 ' + id }}</el-tag
        >
      </div>
      <el-form-item label="目标端口限制">
        <el-radio-group v-model="restricted"
          ><el-radio :value="false">全部目标端口</el-radio
          ><el-radio :value="true">仅允许指定端口</el-radio></el-radio-group
        >
        <el-input
          v-if="restricted"
          v-model="ports"
          type="textarea"
          :rows="2"
          aria-label="目标端口列表"
          placeholder="例如 22, 80, 443，支持空格和换行"
        />
      </el-form-item>
      <el-alert v-if="failure" type="error" :title="failure" :closable="false" role="alert" />
    </el-form>
    <template #footer
      ><el-button :disabled="saving" @click="emit('close')">取消</el-button
      ><el-button type="primary" :disabled="!draft || loading" :loading="saving" @click="save"
        >保存策略</el-button
      ></template
    >
  </el-drawer>
</template>
<style scoped>
.entry-search {
  margin: 12px 0 6px;
}
.selected-entries {
  margin: 12px 0 20px;
}
</style>
