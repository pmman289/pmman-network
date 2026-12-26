<script setup lang="ts">
import { reactive, ref } from 'vue';
import type { FormInstance, FormRules } from 'element-plus';
import { api } from '../../api/admin';
import type { Node, NodeSettings } from '../../types';
import { confirmAction, useMutation, messageOf } from '../../composables/useAdmin';
import { validIP } from '../../utils/validation';
import {
  routeTableRule,
  buildNetwork,
  checkIdentity,
  networkDraft,
  replacesGateway,
} from '../../utils/nodeNetwork';
import NetworkFields from './NetworkFields.vue';
import AccessEntries from './AccessEntries.vue';
import BirdConfig from './BirdConfig.vue';
const { node } = defineProps<{ node: Node }>();
const emit = defineEmits<{ close: [] }>();
const { run, saving, failure } = useMutation();
const active = ref('basic');
const formRef = ref<FormInstance>();
const network = ref(networkDraft(node.network));
const form = reactive({
  name: node.name,
  region: node.region ?? '',
  route_table: node.routeTable ?? '',
  enabled: node.enabled,
  connectable: node.connectable,
  port_forward_snat_ipv4: node.portForwardSnatIpv4 ?? '',
  uploadMbps: node.rateLimit?.uploadMbps ?? 0,
  downloadMbps: node.rateLimit?.downloadMbps ?? 0,
});
const rules: FormRules = {
  name: [{ required: true, whitespace: true, message: '请输入节点名称', trigger: 'blur' }],
  route_table: [routeTableRule],
};
async function save() {
  if (saving.value) return;
  if (!(await formRef.value?.validate().catch(() => false))) {
    active.value = 'basic';
    return;
  }
  const next: NodeSettings = {
    name: form.name.trim(),
    region: form.region.trim(),
    route_table: form.route_table.trim() || null,
    enabled: form.enabled,
    connectable: form.connectable,
    port_forward_snat_ipv4: form.port_forward_snat_ipv4.trim(),
    rate_limit: { uploadMbps: form.uploadMbps, downloadMbps: form.downloadMbps },
  };
  try {
    checkIdentity(form.name, form.region);
    if (next.port_forward_snat_ipv4 && !validIP(next.port_forward_snat_ipv4, 4))
      throw new Error('SNAT 源地址应为单个 IPv4 地址');
    if (!Number.isInteger(form.uploadMbps) || !Number.isInteger(form.downloadMbps))
      throw new Error('上下行限速需使用整数，0 为不限速');
  } catch (cause) {
    failure.value = messageOf(cause);
    return;
  }
  if (JSON.stringify(network.value) !== JSON.stringify(networkDraft(node.network))) {
    try {
      next.network = buildNetwork(network.value, node.network);
    } catch (cause) {
      active.value = 'network';
      failure.value = messageOf(cause);
      return;
    }
  }
  const impacts = [];
  if (node.enabled && !next.enabled) impacts.push('停用节点将撤销活动连接并停止公网入口。');
  else if (node.connectable && !next.connectable)
    impacts.push('关闭客户端接入将撤销活动连接，不再作为 P2P 中转。');
  if (node.routeTable !== next.route_table)
    impacts.push('返回路由表变更将迁移客户端主机路由，请先核对网络配置。');
  if (node.name !== next.name || (node.region ?? '') !== next.region)
    impacts.push('名称或区域变化将影响节点识别。');
  if (next.network && replacesGateway(node.network, next.network))
    impacts.push(
      '网关迁移期间将暂停新连接。若有活动设备，请先单独关闭“允许客户端连接”并保存，完成迁移后再开放接入。',
    );
  else if (next.network) impacts.push('网关或 DNS 更改将影响新的客户端连接。');
  if (
    node.rateLimit.uploadMbps !== form.uploadMbps ||
    node.rateLimit.downloadMbps !== form.downloadMbps
  )
    impacts.push('限速将影响该节点的客户端传输。');
  if ((node.portForwardSnatIpv4 ?? '') !== next.port_forward_snat_ipv4)
    impacts.push('新的 IPv4 转发将使用修改后的源地址。');
  if (impacts.length && !(await confirmAction(impacts.join('') + '确认保存？'))) return;
  await run(
    () => api.node(node.nodeId, next),
    '节点配置已保存，将通过下一次心跳同步',
    () => emit('close'),
  );
}
</script>
<template>
  <el-dialog
    :model-value="true"
    :title="`节点配置 · ${node.name}`"
    width="760px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    destroy-on-close
    @close="emit('close')"
  >
    <el-alert v-if="failure" type="error" :title="failure" :closable="false" role="alert" />
    <el-alert
      v-if="node.pendingGatewayAddresses?.length"
      :title="
        node.gatewayUpgradeRequired ? '旧版节点需要升级才能确认网关迁移' : '网关迁移中，暂停新连接'
      "
      type="warning"
      :closable="false"
      show-icon
    >
      <template v-if="node.gatewayUpgradeRequired">请在节点列表中使用“一键更新”升级节点。</template>
      请保持节点服务启用，刷新节点列表确认迁移完成后再开放接入。
    </el-alert>
    <el-tabs v-model="active">
      <el-tab-pane name="basic" label="基础信息">
        <el-form
          ref="formRef"
          :model="form"
          :rules="rules"
          label-position="top"
          :disabled="saving"
          @submit.prevent="save"
        >
          <div class="node-details muted">
            节点 ID · {{ node.nodeId }} · 接口 · {{ node.wireguardInterface || '待上报' }}
          </div>
          <el-form-item label="节点名称" prop="name"
            ><el-input v-model="form.name" maxlength="128"
          /></el-form-item>
          <el-form-item label="区域" prop="region"
            ><el-input v-model="form.region" maxlength="128" placeholder="例如 Guangzhou"
          /></el-form-item>
          <el-form-item label="WireGuard 服务端公钥">
            <el-input
              :model-value="node.serverPublicKey || '等待节点首次注册后自动生成'"
              readonly
            />
            <div class="form-help">
              公钥由节点首次启动时本地生成并上报，主控不接受手工填写或修改。
            </div>
          </el-form-item>
          <el-form-item label="返回路由表" prop="route_table">
            <el-input
              v-model="form.route_table"
              placeholder="例如 51830 或 ospf_return；留空不安装路由"
              maxlength="64"
            />
            <div class="form-help">节点在此表安装客户端 IPv4 /32、IPv6 /128 主机路由。</div>
          </el-form-item>
          <el-form-item label="IPv4 端口转发 SNAT 源地址">
            <el-input
              v-model="form.port_forward_snat_ipv4"
              placeholder="留空时使用节点 WireGuard IPv4 地址"
              maxlength="15"
            />
            <div class="form-help">
              IPv4 转发到客户端时，节点会用此地址替换来源地址。留空使用节点 WireGuard
              网关地址；请填写客户端可经隧道返回的地址。更改后新连接使用新地址，已建立连接保留原映射。仅
              IPv4 生效，IPv6 转发保持现有行为。
            </div>
          </el-form-item>
          <el-form-item label="启用节点服务">
            <el-switch v-model="form.enabled" />
            <div class="form-help">停用会撤销该节点上的活动连接，端口转发入口也会停止。</div>
          </el-form-item>
          <el-form-item label="允许客户端连接">
            <el-switch
              v-model="form.connectable"
              :disabled="!node.connectable && !!node.pendingGatewayAddresses?.length"
            />
            <div class="form-help">关闭会撤销现有连接，节点可继续作为公网转发入口。</div>
          </el-form-item>
        </el-form>
      </el-tab-pane>
      <el-tab-pane name="entries" label="接入入口" lazy>
        <AccessEntries :node="node" />
      </el-tab-pane>
      <el-tab-pane name="network" label="网络与 DNS" lazy>
        <el-form label-position="top" :disabled="saving" @submit.prevent="save"
          ><NetworkFields
            v-model="network"
            :original="node.network"
            :pending-addresses="node.pendingGatewayAddresses"
        /></el-form>
      </el-tab-pane>
      <el-tab-pane name="rates" label="路由与限速">
        <el-form label-position="top" :disabled="saving" @submit.prevent="save">
          <el-alert
            type="info"
            title="境外分流由客户端内置双栈规则生成。旧版分流路由字段继续保留。"
            :closable="false"
          />
          <div class="form-grid">
            <el-form-item label="客户端上行限速（Mbps）"
              ><el-input-number
                v-model="form.uploadMbps"
                :min="0"
                :max="100000"
                :precision="0"
                controls-position="right"
            /></el-form-item>
            <el-form-item label="客户端下行限速（Mbps）"
              ><el-input-number
                v-model="form.downloadMbps"
                :min="0"
                :max="100000"
                :precision="0"
                controls-position="right"
            /></el-form-item>
          </div>
          <p class="form-help">0 表示不限速。P2P 直连不受此限制。</p>
        </el-form>
      </el-tab-pane>
      <el-tab-pane name="bird" label="路由广播" lazy>
        <BirdConfig :node-id="node.nodeId" />
      </el-tab-pane>
    </el-tabs>
    <template #footer>
      <el-button :disabled="saving" @click="emit('close')">关闭</el-button>
      <el-button
        v-if="!['entries', 'bird'].includes(active)"
        type="primary"
        :loading="saving"
        @click="save"
        >保存配置</el-button
      >
    </template>
  </el-dialog>
</template>
