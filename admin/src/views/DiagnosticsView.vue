<script setup lang="ts">
import { downloadFile, formatBytes } from '../utils/files';
import { ElTableColumn } from 'element-plus';
import { computed, onBeforeUnmount, ref } from 'vue';
import { Download, Search } from '@element-plus/icons-vue';
import { ElMessage } from 'element-plus';
import { api } from '../api/admin';
import type { DiagnosticReport } from '../types';
import { formatDate, usePage, usePagination } from '../composables/useAdmin';
import { useAuthStore } from '../stores/auth';
import PageHeading from '../components/PageHeading.vue';
import ListPagination from '../components/ListPagination.vue';
import { useTableWidth } from '../composables/useTableWidth';

const auth = useAuthStore();
const { compact, narrow } = useTableWidth(806, 510);
const { data: reports, store } = usePage<DiagnosticReport[]>([], api.diagnosticReports);
const query = ref('');
const downloading = ref('');
let alive = true;

const filtered = computed(() =>
  reports.value.filter((report) =>
    `${report.username} ${report.user_id} ${report.report_id}`
      .toLowerCase()
      .includes(query.value.trim().toLowerCase()),
  ),
);
const { page, size, rows } = usePagination(filtered, query);
async function download(report: DiagnosticReport) {
  if (downloading.value) return;
  downloading.value = report.report_id;
  const token = auth.session?.token;
  try {
    const blob = await api.downloadDiagnostic(report.user_id, report.report_id);
    if (!alive || token !== auth.session?.token) return;
    downloadFile(`${report.report_id}.log`, blob);
  } catch (cause) {
    if (alive && token === auth.session?.token)
      ElMessage.error(cause instanceof Error ? cause.message : '下载失败');
  } finally {
    if (alive) downloading.value = '';
  }
}
onBeforeUnmount(() => {
  alive = false;
});

const ReportColumn = ElTableColumn<DiagnosticReport>;
</script>

<template>
  <PageHeading title="客户端日志" description="查看用户上报的诊断报告，每个账户保留最近 5 份">
  </PageHeading>
  <el-card shadow="never">
    <div class="filter-bar">
      <el-input
        v-model="query"
        :prefix-icon="Search"
        placeholder="搜索用户或报告编号"
        aria-label="搜索诊断报告"
        clearable
      />
    </div>
    <el-table
      ref="table"
      v-loading="store.loading && !store.updatedAt"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="report_id"
      :empty-text="query.trim() ? '没有匹配的报告' : '暂无诊断报告'"
    >
      <ReportColumn :label="compact ? '用户 / 报告编号' : '用户'" min-width="148">
        <template #default="{ row }">
          <div class="cell-primary">{{ row.username }}</div>
          <div v-if="compact" class="mono cell-secondary">{{ row.report_id }}</div>
          <div v-if="narrow" class="cell-secondary">
            {{ formatDate(row.uploaded_at) }} · {{ formatBytes(row.size) }}
          </div>
        </template>
      </ReportColumn>
      <ReportColumn v-if="!compact" label="报告编号" min-width="268">
        <template #default="{ row }"
          ><code>{{ row.report_id }}</code></template
        >
      </ReportColumn>
      <ReportColumn v-if="!narrow" label="上报时间" width="174">
        <template #default="{ row }">{{ formatDate(row.uploaded_at) }}</template>
      </ReportColumn>
      <ReportColumn v-if="!narrow" label="大小" width="96">
        <template #default="{ row }">{{ formatBytes(row.size) }}</template>
      </ReportColumn>
      <ReportColumn label="操作" width="84" fixed="right">
        <template #default="{ row }">
          <el-button
            link
            type="primary"
            :icon="Download"
            :loading="downloading === row.report_id"
            :disabled="!!downloading && downloading !== row.report_id"
            @click="download(row)"
            >下载</el-button
          >
        </template>
      </ReportColumn>
    </el-table>
    <ListPagination v-model:page="page" v-model:size="size" :total="filtered.length" />
  </el-card>
</template>
