<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import type { NodeNetworkConfig } from '../../types';
import { api } from '../../api/admin';
import { useRead } from '../../composables/useAdmin';
import GeositeDialog from '../GeositeDialog.vue';
import { needsGeosite, type NetworkDraft } from '../../utils/nodeNetwork';
defineProps<{
  enrolling?: boolean;
  original?: NodeNetworkConfig;
  pendingAddresses?: string[];
}>();
const form = defineModel<NetworkDraft>({ required: true });
const { data: geosite, error, loading, refresh } = useRead(api.geosite);
const needsResource = computed(() => needsGeosite(form.value));
const manage = ref(false);
const resourceTitle = computed(() => {
  if (loading.value) return '正在检查主控 Geosite 资源';
  if (error.value) return '暂时无法确认主控 Geosite 资源';
  return geosite.value
    ? '主控 Geosite 已发布 · ' + geosite.value.version
    : '主控尚未发布 Geosite 资源';
});
watch(
  needsResource,
  (needed) => {
    if (needed) void refresh();
  },
  { immediate: true },
);
watch(manage, (open) => {
  if (!open && needsResource.value) void refresh();
});
</script>
<template>
  <el-alert
    v-if="pendingAddresses?.length"
    type="warning"
    title="旧网关地址仍在保留中"
    :closable="false"
    show-icon
  >
    <p>{{ pendingAddresses.join('、') }}</p>
    节点确认新地址生效且旧地址已移除后，主控才会释放这些地址。如长期未确认，请检查节点是否已启用、在线并已升级。
  </el-alert>
  <div class="form-grid">
    <el-form-item label="IPv4 网关地址（CIDR）" :required="enrolling || !!original?.gateway_ipv4"
      ><el-input v-model="form.gateway_ipv4" placeholder="10.99.0.1/24"
    /></el-form-item>
    <el-form-item label="IPv6 网关地址（CIDR）" :required="enrolling || !!original?.gateway_ipv6"
      ><el-input v-model="form.gateway_ipv6" placeholder="fd99:1000::1/64"
    /></el-form-item>
  </div>
  <div v-if="original?.gateway_ipv4 || original?.gateway_ipv6" class="form-help">
    已配置的网关不能直接清空。改址前请在“基础信息”中关闭“允许客户端连接”并单独保存，撤销现有连接。然后填写同一地址族的新地址，同步修改
    DNS 监听地址或将其留空。待节点确认旧地址已回收，再开放接入。
  </div>
  <el-form-item label="DNS 监听地址">
    <el-input v-model="form.dns_servers" placeholder="例如 10.99.0.1, fd99:1000::1" />
    <div class="form-help">
      留空时使用本节点网关。使用外部 DNS 时，请清空上游及域名规则，并关闭节点 Geosite 分流。{{
        enrolling ? '接入时每种地址族最多填写一个地址。' : ''
      }}
    </div>
  </el-form-item>
  <el-alert
    v-if="needsResource"
    :title="resourceTitle"
    :type="geosite && !error ? 'info' : 'warning'"
    :closable="false"
    show-icon
  >
    <p>
      配置节点 DNS 后，Windows 客户端仍需主控发布 Geosite，即使节点分流已关闭。缺少资源时连接会返回
      HTTP 503。
    </p>
    <el-button link type="primary" @click="manage = true">管理域名规则</el-button>
  </el-alert>
  <GeositeDialog v-model="manage" />
  <el-form-item label="Geosite 分流">
    <el-switch v-model="form.pmmandns_geosite_enabled" />
    <div class="form-help">使用主控发布的域名分类。启用时需有国内、国外两组上游 DNS。</div>
  </el-form-item>
  <div class="form-grid">
    <el-form-item label="国内上游 DNS"
      ><el-input v-model="form.pmmandns_domestic_upstreams" placeholder="例如 223.5.5.5:53"
    /></el-form-item>
    <el-form-item label="国外上游 DNS"
      ><el-input v-model="form.pmmandns_foreign_upstreams" placeholder="例如 1.1.1.1:53"
    /></el-form-item>
  </div>
  <div class="form-help">
    每组最多 4 个上游。上游不能指向本节点网关，即使使用其他端口。全部上游留空时，托管 DNS
    默认使用国内 223.5.5.5、114.114.114.114 和国外 8.8.8.8、1.1.1.1。
  </div>
  <el-form-item label="未命中规则时的默认分组">
    <el-radio-group v-model="form.pmmandns_default_group"
      ><el-radio value="foreign">国外</el-radio
      ><el-radio value="domestic">国内</el-radio></el-radio-group
    >
  </el-form-item>
  <el-form-item label="兼容默认上游 DNS"
    ><el-input v-model="form.pmmandns_upstreams" placeholder="旧配置兼容，仅补充留空的国内或国外组"
  /></el-form-item>
  <div class="form-grid">
    <el-form-item label="国内域名规则"
      ><el-input
        v-model="form.pmmandns_domestic_rules"
        type="textarea"
        :rows="4"
        placeholder="每行一个域名或 domain: 后缀"
    /></el-form-item>
    <el-form-item label="国外域名规则"
      ><el-input
        v-model="form.pmmandns_foreign_rules"
        type="textarea"
        :rows="4"
        placeholder="每行一个域名或 domain: 后缀"
    /></el-form-item>
  </div>
  <el-form-item label="高级精确规则（兼容旧配置）">
    <el-input
      v-model="form.pmmandns_rules"
      type="textarea"
      :rows="3"
      placeholder="example.com=8.8.8.8,1.1.1.1"
    />
    <div class="form-help">
      每行一个域名后缀，等号后填写国内或国外整组上游，地址和端口需匹配。默认端口 53 可以省略。
    </div>
  </el-form-item>
</template>
