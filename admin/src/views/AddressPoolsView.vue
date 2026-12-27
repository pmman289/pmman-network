<script setup lang="ts">
import { ElTableColumn } from 'element-plus';
import { computed, reactive, ref, watch } from 'vue';
import { onBeforeRouteLeave } from 'vue-router';
import { Search, Plus } from '@element-plus/icons-vue';
import { addressPoolsApi, type AddressPool, type PoolList } from '../api/addressPools';
import {
  confirmAction,
  useMutation,
  usePage,
  usePagination,
  messageOf,
} from '../composables/useAdmin';
import { cidrList } from '../utils/validation';
import { useTableWidth } from '../composables/useTableWidth';
import PageHeading from '../components/PageHeading.vue';
import ListPagination from '../components/ListPagination.vue';

const { data, store } = usePage<PoolList | null>(null, addressPoolsApi.list);
const { saving, run, failure } = useMutation();
const editing = ref(false);
const draft = reactive({
  id: null as string | null,
  revision: 0,
  name: '',
  description: '',
  segments: '',
  exclusions: '',
});
const defaults = reactive({ ipv4: '', ipv6: '', revision: 0 });
const v4Pools = computed(() => data.value?.pools.filter((p) => p.ipv4.capacity !== '0') ?? []);
const v6Pools = computed(() => data.value?.pools.filter((p) => p.ipv6.capacity !== '0') ?? []);
const search = ref('');
const filtered = computed(
  () =>
    data.value?.pools.filter((p) =>
      [p.name, p.description, ...p.segments].some((value) =>
        value.toLowerCase().includes(search.value.trim().toLowerCase()),
      ),
    ) ?? [],
);
const { page, size, rows } = usePagination(filtered, search);
const dirty = ref(false);
const outdated = computed(() => dirty.value && defaults.revision !== data.value?.revision);
function resetDefaults() {
  if (!data.value) return;
  Object.assign(defaults, {
    ipv4: data.value.ipv4_pool_id,
    ipv6: data.value.ipv6_pool_id,
    revision: data.value.revision,
  });
  dirty.value = false;
}
watch(data, () => {
  if (!dirty.value) resetDefaults();
});
onBeforeRouteLeave(
  (to) =>
    to.path === '/login' ||
    !(editing.value || dirty.value) ||
    confirmAction('地址池有未保存的更改，离开后将丢弃草稿。确认离开？'),
);

function open(pool?: AddressPool) {
  if (!data.value) return;
  Object.assign(draft, {
    id: pool?.pool_id ?? null,
    revision: data.value.revision,
    name: pool?.name ?? '',
    description: pool?.description ?? '',
    segments: pool?.segments.join('\n') ?? '',
    exclusions: pool?.exclusions.join('\n') ?? '',
  });
  failure.value = '';
  editing.value = true;
}
async function save() {
  if (saving.value) return;
  let segments: string[], exclusions: string[];
  try {
    segments = cidrList(draft.segments);
    exclusions = cidrList(draft.exclusions);
    if (!draft.name.trim() || !segments.length) throw new Error('请填写地址池名称和至少一条地址段');
  } catch (cause) {
    failure.value = messageOf(cause);
    return;
  }
  if (
    !(await confirmAction(
      '保存地址池？现有连接保持不变，移出地址池的自动地址将在下次连接时重新分配。',
    ))
  )
    return;
  await run(
    () =>
      addressPoolsApi.save(draft.id, {
        revision: draft.revision,
        name: draft.name.trim(),
        description: draft.description.trim(),
        segments,
        exclusions,
      }),
    '地址池已保存',
    () => {
      editing.value = false;
    },
  );
}
async function saveDefaults() {
  if (
    saving.value ||
    !dirty.value ||
    outdated.value ||
    !(await confirmAction('修改双栈主地址池？跟随主池的用户将在下次连接时应用新配置。'))
  )
    return;
  await run(
    () => addressPoolsApi.defaults(defaults.revision, defaults.ipv4, defaults.ipv6),
    '主地址池已保存',
    () => {
      dirty.value = false;
    },
  );
}
async function remove(pool: AddressPool) {
  const revision = data.value?.revision;
  if (
    saving.value ||
    revision === undefined ||
    !(await confirmAction(
      `删除地址池「${pool.name}」？存在主池、用户策略或未释放租约引用时不能删除。`,
      '删除',
    ))
  )
    return;
  await run(() => addressPoolsApi.remove(pool.pool_id, revision), '地址池已删除');
}

const PoolColumn = ElTableColumn<AddressPool>;
const { compact, narrow } = useTableWidth(950, 610);
const families = ['ipv4', 'ipv6'] as const;
</script>
<template>
  <PageHeading title="地址池" description="按地址族选择主池，分段维护分配范围和保留地址。">
    <el-button type="primary" :icon="Plus" :disabled="saving || !data" @click="open()"
      >新增地址池</el-button
    >
  </PageHeading>
  <el-alert v-if="failure && !editing" :title="failure" type="error" show-icon :closable="false" />
  <el-card v-loading="store.loading && !data" shadow="never">
    <template #header>主地址池</template>
    <el-alert
      v-if="outdated"
      type="warning"
      title="服务器配置已经更新，已保留当前草稿。请恢复最新主池后重新选择。"
      :closable="false"
    />
    <el-form label-position="top" :disabled="saving || !data" @submit.prevent="saveDefaults">
      <div class="form-grid">
        <el-form-item label="IPv4 主地址池"
          ><el-select v-model="defaults.ipv4" @change="dirty = true">
            <el-option
              v-for="p in v4Pools"
              :key="p.pool_id"
              :label="p.name"
              :value="p.pool_id"
            /> </el-select
        ></el-form-item>
        <el-form-item label="IPv6 主地址池"
          ><el-select v-model="defaults.ipv6" @change="dirty = true">
            <el-option
              v-for="p in v6Pools"
              :key="p.pool_id"
              :label="p.name"
              :value="p.pool_id"
            /> </el-select
        ></el-form-item>
      </div>
      <el-button
        type="primary"
        native-type="submit"
        :loading="saving && !editing"
        :disabled="!dirty || outdated"
        >保存主池</el-button
      >
      <el-button v-if="dirty" @click="resetDefaults">恢复最新主池</el-button>
    </el-form>
  </el-card>
  <el-card shadow="never">
    <div class="filter-bar">
      <el-input
        v-model="search"
        :prefix-icon="Search"
        clearable
        aria-label="搜索地址池"
        placeholder="搜索名称、说明或地址段"
      />
    </div>
    <el-table
      ref="table"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="pool_id"
      empty-text="暂无符合条件的地址池"
    >
      <PoolColumn v-if="compact" type="expand" width="36">
        <template #default="{ row }">
          <el-descriptions :column="1" :label-width="52" size="small">
            <el-descriptions-item label="名称">{{ row.name }}</el-descriptions-item>
            <el-descriptions-item v-if="row.description" label="说明">{{
              row.description
            }}</el-descriptions-item>
            <el-descriptions-item v-if="narrow || row.segments.length > 4" label="地址段">
              {{ row.segments.join('、') }}
            </el-descriptions-item>
            <el-descriptions-item
              v-for="family in families"
              :key="family"
              :label="family === 'ipv4' ? 'IPv4' : 'IPv6'"
            >
              容量 {{ row[family].capacity }}，占用 {{ row[family].allocated }}，待释放
              {{ row[family].releasing }}，剩余 {{ row[family].available }}
            </el-descriptions-item>
            <el-descriptions-item v-if="row.warnings.length" label="路由">
              {{ row.warnings.join('；') }}
            </el-descriptions-item>
          </el-descriptions>
        </template>
      </PoolColumn>
      <PoolColumn label="名称" :min-width="narrow ? 110 : 144">
        <template #default="{ row }">
          <div class="cell-primary">
            <el-text truncated>{{ row.name }}</el-text>
          </div>
          <el-tag v-if="narrow" size="small" :type="row.warnings.length ? 'warning' : 'success'">
            {{ row.warnings.length ? '检查内网 CIDR' : '自动下发' }}
          </el-tag>
          <div v-else-if="row.description">
            <el-text truncated size="small" type="info">{{ row.description }}</el-text>
          </div>
        </template>
      </PoolColumn>
      <PoolColumn v-if="!narrow" label="地址段" min-width="180"
        ><template #default="{ row }"
          ><div v-for="s in row.segments.slice(0, 4)" :key="s">{{ s }}</div>
          <span v-if="row.segments.length > 4">共 {{ row.segments.length }} 段</span></template
        ></PoolColumn
      >
      <template v-if="!compact">
        <PoolColumn
          v-for="family in families"
          :key="family"
          :label="family === 'ipv4' ? 'IPv4' : 'IPv6'"
          min-width="190"
        >
          <template #default="{ row }">
            <div>容量 {{ row[family].capacity }}</div>
            <div>占用 {{ row[family].allocated }} · 待释放 {{ row[family].releasing }}</div>
            <div>剩余 {{ row[family].available }}</div>
          </template>
        </PoolColumn>
      </template>
      <PoolColumn v-if="!narrow" label="路由" min-width="136"
        ><template #default="{ row }"
          ><el-tooltip v-if="row.warnings.length" :content="row.warnings.join('；')"
            ><el-tag type="warning">检查内网 CIDR</el-tag></el-tooltip
          ><el-tag v-else type="success">自动下发</el-tag></template
        ></PoolColumn
      >
      <PoolColumn label="操作" width="104" :fixed="narrow ? false : 'right'"
        ><template #default="{ row }"
          ><el-button link type="primary" :disabled="saving" @click="open(row)">编辑</el-button
          ><el-button
            link
            type="danger"
            :disabled="saving || [data?.ipv4_pool_id, data?.ipv6_pool_id].includes(row.pool_id)"
            :title="
              [data?.ipv4_pool_id, data?.ipv6_pool_id].includes(row.pool_id)
                ? '请先切换主地址池'
                : '删除地址池'
            "
            @click="remove(row)"
            >删除</el-button
          ></template
        ></PoolColumn
      > </el-table
    ><ListPagination v-model:page="page" v-model:size="size" :total="filtered.length" />
  </el-card>
  <el-dialog
    v-model="editing"
    :title="draft.id ? '编辑地址池' : '新增地址池'"
    width="640px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    destroy-on-close
    @closed="failure = ''"
  >
    <el-alert v-if="failure" :title="failure" type="error" show-icon :closable="false" />
    <el-form label-position="top" :disabled="saving" @submit.prevent="save">
      <el-form-item label="名称" required
        ><el-input v-model="draft.name" maxlength="128"
      /></el-form-item>
      <el-form-item label="说明"
        ><el-input v-model="draft.description" maxlength="2048"
      /></el-form-item>
      <el-form-item label="地址段" required
        ><el-input
          v-model="draft.segments"
          type="textarea"
          :rows="7"
          placeholder="每行一条 CIDR，支持 IPv4、IPv6、/32 和 /128"
      /></el-form-item>
      <el-form-item label="保留地址"
        ><el-input
          v-model="draft.exclusions"
          type="textarea"
          :rows="4"
          placeholder="每行一条 CIDR，单地址使用 /32 或 /128"
      /></el-form-item>
    </el-form>
    <template #footer
      ><el-button :disabled="saving" @click="editing = false">取消</el-button
      ><el-button
        type="primary"
        :loading="saving"
        :disabled="!draft.name.trim() || !draft.segments.trim()"
        @click="save"
        >保存</el-button
      ></template
    >
  </el-dialog>
</template>
