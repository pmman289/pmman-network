<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { onBeforeRouteLeave } from 'vue-router';
import { addressPoolsApi } from '../api/addressPools';
import { networkSnapshot } from '../api/resources';
import { cidrList } from '../utils/validation';
import { confirmAction, useMutation, usePage, messageOf } from '../composables/useAdmin';
import PageHeading from '../components/PageHeading.vue';

const { data, store } = usePage<Awaited<ReturnType<typeof networkSnapshot>> | null>(
  null,
  networkSnapshot,
);
const { saving, run, failure } = useMutation();
const routes = ref('');
const original = ref('');
const dirty = computed(() => routes.value !== original.value);
const changed = computed(
  () => dirty.value && data.value?.settings.internal_cidrs.join('\n') !== original.value,
);
const automaticRoutes = computed(() =>
  [...new Set(data.value?.pools.pools.flatMap((pool) => pool.segments) ?? [])].join('\n'),
);
function reset() {
  routes.value = original.value = data.value?.settings.internal_cidrs.join('\n') ?? '';
  failure.value = '';
}
watch(data, () => {
  if (!dirty.value) reset();
});
onBeforeRouteLeave(
  (to) =>
    to.path === '/login' ||
    !dirty.value ||
    confirmAction('附加内网路由尚未保存，离开后将丢弃更改。确认离开？'),
);
async function save() {
  if (saving.value || !data.value || !dirty.value) return;
  let values: string[];
  try {
    values = cidrList(routes.value);
    if (!values.length || values.length > 1000) throw new Error('请填写 1 至 1000 条附加路由');
  } catch (error) {
    failure.value = messageOf(error);
    return;
  }
  if (
    !(await confirmAction(
      changed.value
        ? '服务器的附加路由已有更新。确认使用当前草稿覆盖最新配置？'
        : '保存附加路由？新连接将同时使用这些路由和地址池网段。',
    ))
  )
    return;
  await run(
    () => addressPoolsApi.saveRoutes(values),
    '内网路由已保存',
    (settings) => {
      original.value = routes.value = settings.internal_cidrs.join('\n');
    },
  );
}
</script>
<template>
  <PageHeading title="网络配置" description="配置客户端内网路由" />
  <el-alert v-if="failure" :title="failure" type="error" show-icon :closable="false" />
  <el-alert
    v-if="changed"
    title="主控附加路由已变化。保留了未保存的草稿，可恢复最新配置。"
    type="warning"
    :closable="false"
  /><el-card v-loading="store.loading && !data" shadow="never">
    <template #header>内网路由</template>
    <el-form
      label-position="top"
      class="settings-form"
      :disabled="saving || !data"
      @submit.prevent="save"
    >
      <el-form-item label="地址池路由（自动）">
        <el-input :model-value="automaticRoutes" type="textarea" :rows="4" readonly />
        <div class="form-help">随地址池自动维护，新连接生效。</div>
      </el-form-item>
      <el-form-item label="附加内网 CIDR" required
        ><el-input
          v-model="routes"
          type="textarea"
          :rows="8"
          placeholder="每行一个 IPv4 或 IPv6 网段"
        />
        <div class="form-help">与地址池网段合并下发，重复项自动去除。</div></el-form-item
      >
      <div class="page-actions">
        <el-button
          type="primary"
          native-type="submit"
          :loading="saving"
          :disabled="!data || !routes.trim() || !dirty"
          >保存配置</el-button
        ><el-button :disabled="!data" @click="reset">恢复最新配置</el-button
        ><el-button @click="$router.push('/address-pools')">地址池管理</el-button>
      </div>
    </el-form>
  </el-card>
</template>
