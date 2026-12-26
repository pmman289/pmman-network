<script setup lang="ts">
import type { NetworkDraft } from '../../utils/nodeNetwork';
defineProps<{ enrolling?: boolean }>();
const form = defineModel<NetworkDraft>({ required: true });
</script>
<template>
  <div class="form-grid">
    <el-form-item label="IPv4 网关地址（CIDR）" :required="enrolling"
      ><el-input v-model="form.gateway_ipv4" placeholder="10.99.0.1/24"
    /></el-form-item>
    <el-form-item label="IPv6 网关地址（CIDR）" :required="enrolling"
      ><el-input v-model="form.gateway_ipv6" placeholder="fd99:1000::1/64"
    /></el-form-item>
  </div>
  <el-form-item label="DNS 监听地址">
    <el-input v-model="form.dns_servers" placeholder="例如 10.99.0.1, fd99:1000::1" />
    <div class="form-help">
      监听网关地址且没有手动指定上游时，主控会生成默认配置。{{
        enrolling ? '接入时每种地址族最多填写一个地址。' : ''
      }}
    </div>
  </el-form-item>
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
  <el-form-item label="未命中规则时的默认分组">
    <el-radio-group v-model="form.pmmandns_default_group"
      ><el-radio value="foreign">国外</el-radio
      ><el-radio value="domestic">国内</el-radio></el-radio-group
    >
  </el-form-item>
  <el-form-item label="兼容默认上游 DNS"
    ><el-input v-model="form.pmmandns_upstreams" placeholder="旧配置兼容，填写后优先于默认分组"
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
  <el-form-item label="高级精确规则（兼容旧配置）"
    ><el-input
      v-model="form.pmmandns_rules"
      type="textarea"
      :rows="3"
      placeholder="example.com=1.1.1.1:53"
  /></el-form-item>
</template>
