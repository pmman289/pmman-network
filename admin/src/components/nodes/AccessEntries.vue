<script setup lang="ts">
import { ElTableColumn } from 'element-plus';
import { reactive, ref } from 'vue';
import { api } from '../../api/admin';
import { useRead, useMutation, confirmAction, messageOf } from '../../composables/useAdmin';
import { checkIdentity, checkEndpoints } from '../../utils/nodeNetwork';
import type { Node, NodeAccessEntry, NodeAccessDraft } from '../../types';

const props = defineProps<{ node: Node }>();
const {
  data: entries,
  error,
  loading,
  refresh,
} = useRead(() => api.nodeEntries(props.node.nodeId));
const { run, saving, failure } = useMutation();
const editing = ref<NodeAccessEntry | null>(null);
const dialog = ref(false);
const form = reactive<NodeAccessDraft>({
  name: '',
  region: '',
  wireguard_endpoint: '',
  probe_endpoint: '',
  probe_mode: 'udp',
  enabled: true,
  sort_order: 0,
  is_default: false,
});
void refresh();
function open(entry?: NodeAccessEntry) {
  editing.value = entry ?? null;
  Object.assign(form, {
    name: entry?.name ?? '',
    region: entry ? (entry.region ?? '') : (props.node.region ?? ''),
    wireguard_endpoint: entry?.wireguardEndpoint ?? '',
    probe_endpoint: entry?.probeEndpoint ?? '',
    probe_mode: entry?.probeMode ?? 'udp',
    enabled: entry?.enabled ?? true,
    sort_order: entry?.sortOrder ?? 0,
    is_default: entry?.isDefault ?? !entries.value?.length,
  });
  failure.value = '';
  dialog.value = true;
}
async function save() {
  if (saving.value) return;
  const next = {
    ...form,
    name: form.name.trim(),
    region: form.region?.trim() || null,
    wireguard_endpoint: form.wireguard_endpoint.trim(),
    probe_endpoint: form.probe_endpoint.trim(),
  };
  try {
    checkIdentity(next.name, next.region ?? '');
    checkEndpoints(next.wireguard_endpoint, next.probe_endpoint);
    if (!Number.isInteger(next.sort_order)) throw new Error('排序应为整数');
  } catch (cause) {
    failure.value = messageOf(cause);
    return;
  }
  const current = editing.value;
  const changesDefault = next.is_default && !current?.isDefault && entries.value?.length;
  if (
    (changesDefault || (current?.enabled && !next.enabled)) &&
    !(await confirmAction(
      '变更入口会影响后续连接。旧客户端使用默认入口，停用入口会阻止新连接。确认保存？',
    ))
  )
    return;
  await run(
    () =>
      current
        ? api.editNodeEntry(props.node.nodeId, current.entryId, next)
        : api.createNodeEntry(props.node.nodeId, next),
    '接入入口已保存',
    () => {
      dialog.value = false;
      void refresh();
    },
    false,
  );
}
async function remove(entry: NodeAccessEntry) {
  if (
    saving.value ||
    entry.isDefault ||
    !(await confirmAction(`删除接入入口「${entry.name}」？请先撤销仍在使用它的设备。`, '删除'))
  )
    return;
  await run(
    () => api.deleteNodeEntry(props.node.nodeId, entry.entryId),
    '接入入口已删除',
    () => void refresh(),
    false,
  );
}

const EntryColumn = ElTableColumn<NodeAccessEntry>;
</script>
<template>
  <el-alert
    title="入口共用物理节点的身份、路由和 DNS"
    description="停用入口只阻止新连接。端口转发使用单独的公网入口。"
    type="info"
    :closable="false"
  />
  <div class="bird-toolbar">
    <el-button type="primary" :disabled="saving || loading || !entries" @click="open()"
      >新增入口</el-button
    >
    <el-button :loading="loading" :disabled="saving" @click="refresh">刷新入口</el-button>
  </div>
  <el-alert v-if="error" type="error" :title="error" :closable="false" />
  <el-table
    v-loading="loading"
    :scrollbar-tabindex="0"
    :data="entries ?? []"
    row-key="entryId"
    empty-text="尚未创建入口"
  >
    <EntryColumn label="名称 / 地域" min-width="158"
      ><template #default="{ row }"
        ><div class="cell-primary">
          {{ row.name }} <el-tag v-if="row.isDefault" size="small">默认</el-tag>
        </div>
        <div class="cell-secondary">
          {{ row.region || '未设置地域' }} · 排序 {{ row.sortOrder }}
        </div></template
      ></EntryColumn
    >
    <EntryColumn label="状态" width="84"
      ><template #default="{ row }"
        ><el-tag size="small" :type="row.enabled ? 'success' : 'info'">{{
          row.enabled ? '启用' : '停用'
        }}</el-tag></template
      ></EntryColumn
    >
    <EntryColumn label="WireGuard / 延迟探测" min-width="240"
      ><template #default="{ row }"
        ><div class="mono">{{ row.wireguardEndpoint }}</div>
        <div class="cell-secondary">
          {{ row.probeMode === 'icmp' ? 'ICMP' : 'UDP' }} · {{ row.probeEndpoint }}
        </div></template
      ></EntryColumn
    >
    <EntryColumn label="操作" fixed="right" width="112"
      ><template #default="{ row }"
        ><el-button link type="primary" :disabled="saving" @click="open(row)">编辑</el-button
        ><el-button
          link
          type="danger"
          :disabled="saving || row.isDefault"
          :title="row.isDefault ? '请先指定其他默认入口' : '删除入口'"
          @click="remove(row)"
          >删除</el-button
        ></template
      ></EntryColumn
    >
  </el-table>
  <el-dialog
    v-model="dialog"
    :title="editing ? '编辑接入入口' : '新增接入入口'"
    width="560px"
    append-to-body
    destroy-on-close
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
  >
    <el-alert v-if="failure" :title="failure" type="error" :closable="false" role="alert" />
    <el-form label-position="top" :disabled="saving" @submit.prevent="save">
      <div class="form-grid">
        <el-form-item label="入口名称" required
          ><el-input v-model="form.name" maxlength="128"
        /></el-form-item>
        <el-form-item label="地域"><el-input v-model="form.region" maxlength="128" /></el-form-item>
      </div>
      <el-form-item label="WireGuard 公网地址" required
        ><el-input v-model="form.wireguard_endpoint" placeholder="vpn.example.com:51820"
      /></el-form-item>
      <el-form-item label="探测目标地址" required
        ><el-input v-model="form.probe_endpoint" placeholder="probe.example.com:51840"
      /></el-form-item>
      <div class="form-grid">
        <el-form-item label="延迟探测方式"
          ><el-select v-model="form.probe_mode"
            ><el-option label="UDP 挑战回显" value="udp" /><el-option
              label="ICMP Echo"
              value="icmp" /></el-select
        ></el-form-item>
        <el-form-item label="排序" required
          ><el-input-number
            v-model="form.sort_order"
            :min="-2147483648"
            :max="2147483647"
            :precision="0"
        /></el-form-item>
        <el-form-item label="启用入口"><el-switch v-model="form.enabled" /></el-form-item>
        <el-form-item label="默认入口"
          ><el-switch
            v-model="form.is_default"
            :disabled="!!editing?.isDefault || !entries?.length"
        /></el-form-item>
      </div>
      <p class="form-help">
        两种探测方式均需填写端口，ICMP 只使用目标主机。探测失败不会自动切换协议。
      </p>
    </el-form>
    <template #footer>
      <el-button :disabled="saving" @click="dialog = false">取消</el-button>
      <el-button type="primary" :loading="saving" @click="save">保存入口</el-button>
    </template>
  </el-dialog>
</template>
