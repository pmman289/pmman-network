<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { parsePorts, validateForwardPolicy } from '../utils/forwarding';
import type { InvitationGrant } from '../../../shared/invitations';
import type { PortForwardEntry } from '../types';
const model = defineModel<InvitationGrant>({ required: true });
const props = defineProps<{ entries: PortForwardEntry[] }>();
const portError = ref('');
const ports = ref('');
watch(
  () => model.value,
  () => {
    ports.value = model.value.port_forward.allowed_target_ports?.join(', ') ?? '';
    portError.value = '';
  },
  { immediate: true },
);
watch(ports, (v) => {
  if (!v.trim()) {
    model.value.port_forward.allowed_target_ports = null;
    portError.value = '';
    return;
  }
  try {
    model.value.port_forward.allowed_target_ports = parsePorts(v, true);
    portError.value = '';
  } catch (error) {
    portError.value = error instanceof Error ? error.message : '端口格式无效';
  }
});
watch(
  () => model.value.port_forward.enabled,
  (enabled) => {
    if (enabled && model.value.port_forward.max_active_forwards === 0)
      model.value.port_forward.max_active_forwards = 1;
  },
);
const invalid = computed(() =>
  validateForwardPolicy(model.value.port_forward, props.entries, true),
);
defineExpose({
  valid: () => !invalid.value && (!model.value.port_forward.enabled || !portError.value),
});
</script>
<template>
  <el-divider content-position="left">受邀用户权限</el-divider>
  <el-form-item label="接入模式"
    ><div class="capability-grid">
      <el-checkbox v-model="model.allow_ipv4_split">IPv4 境外分流</el-checkbox
      ><el-checkbox v-model="model.allow_ipv4_global">IPv4 全局</el-checkbox>
      <el-checkbox v-model="model.allow_ipv6_split">IPv6 境外分流</el-checkbox
      ><el-checkbox v-model="model.allow_ipv6_global">IPv6 全局</el-checkbox>
    </div></el-form-item
  >
  <el-form-item label="端口转发"><el-switch v-model="model.port_forward.enabled" /></el-form-item>
  <template v-if="model.port_forward.enabled || !!invalid">
    <el-form-item label="转发额度" required
      ><el-input-number
        v-model="model.port_forward.max_active_forwards"
        :min="model.port_forward.enabled ? 1 : 0"
        :max="1024"
        :precision="0"
    /></el-form-item>
    <el-form-item label="可用入口" required
      ><el-select
        v-model="model.port_forward.allowed_entry_ids"
        multiple
        filterable
        placeholder="选择入口"
        ><el-option
          v-for="entry in entries"
          :key="entry.entry_id"
          :label="entry.name"
          :value="entry.entry_id"
          :disabled="
            !entry.enabled && !model.port_forward.allowed_entry_ids.includes(entry.entry_id)
          " /></el-select
    ></el-form-item>
    <el-form-item label="允许协议"
      ><el-checkbox-group v-model="model.port_forward.allowed_protocols"
        ><el-checkbox value="tcp">TCP</el-checkbox
        ><el-checkbox value="udp">UDP</el-checkbox></el-checkbox-group
      ></el-form-item
    >
    <el-form-item label="地址族"
      ><el-checkbox-group v-model="model.port_forward.allowed_families"
        ><el-checkbox value="ipv4">IPv4</el-checkbox
        ><el-checkbox value="ipv6">IPv6</el-checkbox></el-checkbox-group
      ></el-form-item
    >
    <el-form-item label="目标端口" :error="portError"
      ><el-input v-model="ports" placeholder="留空允许全部；多个端口用逗号分隔"
    /></el-form-item>
  </template>
  <el-alert v-if="invalid" type="warning" :title="invalid" :closable="false" show-icon />
  <el-text type="info" size="small">新用户为普通账户，不包含邀请资格。</el-text>
</template>
