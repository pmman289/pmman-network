<script setup lang="ts">
import { reactive, ref } from 'vue';
import type { FormInstance, FormRules } from 'element-plus';
import type {
  Node,
  PortForwardEntry,
  PortForwardEntryDraft,
  PortForwardProtocol,
} from '../../types';
import { api } from '../../api/admin';
import { confirmAction, messageOf, useMutation } from '../../composables/useAdmin';
import { entryIdError, formatRange, parsePorts, parseRanges } from '../../utils/forwarding';
import { byteLength, validIP, validHost } from '../../utils/validation';
const { nodes, entry, entries } = defineProps<{
  nodes: Node[];
  entry: PortForwardEntry | null;
  entries: PortForwardEntry[];
}>();
const emit = defineEmits<{ close: [] }>();
const { saving, run, failure } = useMutation();
const formRef = ref<FormInstance>();
let nextId = 0;
const rangeRow = (value = '') => ({ id: nextId++, value });
const form = reactive({
  entry_id: entry?.entry_id ?? '',
  node_id: entry?.node_id ?? nodes[0]?.nodeId ?? '',
  name: entry?.name ?? '',
  public_address: entry?.public_address ?? '',
  hostname: entry?.hostname ?? '',
  family: entry?.family ?? 'ipv4',
  enabled: entry?.enabled ?? true,
  protocols: [...(entry?.protocols ?? ['tcp'])] as PortForwardProtocol[],
  ranges: entry?.port_ranges.map((range) => rangeRow(formatRange(range))) ?? [
    rangeRow('20000-20999'),
  ],
  reserved: entry?.reserved_ports.join(', ') ?? '',
});
const rules: FormRules = {
  entry_id: [
    {
      required: true,
      validator: (_r, value: string, done) => {
        const error = entryIdError(value, entries, !!entry);
        done(error ? new Error(error) : undefined);
      },
      trigger: 'blur',
    },
  ],
  name: [{ required: true, whitespace: true, message: '请输入入口名称', trigger: 'blur' }],
  node_id: [{ required: true, message: '请选择所属节点', trigger: 'change' }],
  public_address: [
    {
      required: true,
      validator: (_r, value: string, done) =>
        done(
          validIP(value, form.family === 'ipv4' ? 4 : 6)
            ? undefined
            : new Error('请填写与地址族匹配的单个 IP'),
        ),
      trigger: 'blur',
    },
  ],
  hostname: [
    {
      validator: (_r, value: string, done) =>
        done(!value || validHost(value) ? undefined : new Error('请填写有效域名')),
      trigger: 'blur',
    },
  ],
  protocols: [
    { type: 'array', required: true, min: 1, message: '请至少选择一个协议', trigger: 'change' },
  ],
};
async function submit() {
  if (saving.value || !(await formRef.value?.validate().catch(() => false))) return;
  let draft: PortForwardEntryDraft;
  try {
    const { ranges, reserved, hostname, ...data } = form;
    if (byteLength(data.name) > 128 || /\p{Cc}/u.test(data.name))
      throw new Error('入口名称不能包含控制字符，最多 128 个 UTF-8 字节');
    if (ranges.some((r) => !r.value.trim())) throw new Error('请填写端口范围或移除空行');
    draft = {
      ...data,
      hostname: hostname || null,
      port_ranges: parseRanges(ranges.map((r) => r.value).join(',')),
      reserved_ports: parsePorts(reserved),
    };
  } catch (error) {
    failure.value = messageOf(error);
    return;
  }
  if (
    entry &&
    !(await confirmAction(
      '变更入口、端口范围或启用状态会影响后续分配，现有租约冲突时需要先释放。确认保存？',
    ))
  )
    return;
  await run(
    () =>
      entry ? api.editPortForwardEntry(entry.entry_id, draft) : api.savePortForwardEntry(draft),
    '公网入口已保存',
    () => emit('close'),
  );
}
</script>
<template>
  <el-dialog
    :model-value="true"
    :title="entry ? '编辑公网入口' : '新增公网入口'"
    width="672px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    @close="emit('close')"
  >
    <el-alert v-if="failure" type="error" :title="failure" :closable="false" role="alert" />
    <el-alert
      v-if="!nodes.length"
      type="warning"
      title="请先完成物理节点注册。"
      :closable="false"
    />
    <el-form
      ref="formRef"
      :model="form"
      :rules="rules"
      label-position="top"
      :disabled="saving"
      @submit.prevent="submit"
    >
      <div class="form-grid">
        <el-form-item label="入口 ID" prop="entry_id"
          ><el-input
            v-model.trim="form.entry_id"
            :disabled="!!entry"
            placeholder="例如 gz-v4-main"
            maxlength="128"
        /></el-form-item>
        <el-form-item label="节点" prop="node_id"
          ><el-select v-model="form.node_id" filterable
            ><el-option
              v-for="n in nodes"
              :key="n.nodeId"
              :label="n.name + ' · ' + n.nodeId"
              :value="n.nodeId" /></el-select
        ></el-form-item>
        <el-form-item label="入口名称" prop="name"
          ><el-input v-model.trim="form.name"
        /></el-form-item>
        <el-form-item label="地址族"
          ><el-radio-group v-model="form.family"
            ><el-radio-button value="ipv4">IPv4</el-radio-button
            ><el-radio-button value="ipv6">IPv6</el-radio-button></el-radio-group
          ></el-form-item
        >
        <el-form-item label="公网地址" prop="public_address"
          ><el-input
            v-model.trim="form.public_address"
            :placeholder="form.family === 'ipv4' ? '203.0.113.10' : '2001:db8::10'"
        /></el-form-item>
        <el-form-item label="域名（可选）" prop="hostname"
          ><el-input v-model.trim="form.hostname" placeholder="gz.example.com"
        /></el-form-item>
        <el-form-item label="支持协议" prop="protocols"
          ><el-checkbox-group v-model="form.protocols"
            ><el-checkbox value="tcp">TCP</el-checkbox
            ><el-checkbox value="udp">UDP</el-checkbox></el-checkbox-group
          ></el-form-item
        >
        <el-form-item label="入口状态"
          ><el-switch v-model="form.enabled" active-text="启用"
        /></el-form-item>
      </div>
      <el-form-item label="端口范围" required>
        <div v-for="(range, index) in form.ranges" :key="range.id" class="range-row">
          <el-input
            v-model="range.value"
            :aria-label="'端口范围 ' + (index + 1)"
            placeholder="例如 20000-20999, 30000"
          />
          <el-button
            :disabled="form.ranges.length === 1"
            :aria-label="'移除范围 ' + (index + 1)"
            @click="form.ranges.splice(index, 1)"
            >移除</el-button
          >
        </div>
        <el-button link type="primary" @click="form.ranges.push(rangeRow())">添加范围</el-button>
        <p class="form-help">可粘贴多段范围，用逗号或空格分隔，范围不得重叠。</p>
      </el-form-item>
      <el-form-item label="保留端口"
        ><el-input v-model="form.reserved" placeholder="例如 20022, 20080" />
        <p class="form-help">请排除已被 SSH、DNS、WireGuard 或探测服务占用的端口。</p></el-form-item
      >
    </el-form>
    <template #footer>
      <el-button :disabled="saving" @click="emit('close')">取消</el-button>
      <el-button type="primary" :loading="saving" :disabled="!nodes.length" @click="submit"
        >保存入口</el-button
      >
    </template>
  </el-dialog>
</template>
<style scoped>
.range-row {
  display: flex;
  gap: 8px;
  width: 100%;
  margin-bottom: 8px;
}
</style>
