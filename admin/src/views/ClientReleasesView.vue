<script setup lang="ts">
import { ElTableColumn } from 'element-plus';
import { computed, reactive, ref, watch } from 'vue';
import type { FormInstance, FormRules, UploadFile, UploadUserFile } from 'element-plus';
import { compare, valid, gt } from 'semver';
import { byteLength } from '../utils/validation';
import { formatBytes } from '../utils/files';
import {
  isUpdateFileName,
  isUpdatePackage,
  packageHeaderBytes,
  readPackageMetadata,
} from '../utils/releasePackage.mjs';
import ListPagination from '../components/ListPagination.vue';
import { ElMessage } from 'element-plus';
import { Plus, UploadFilled } from '@element-plus/icons-vue';
import { api } from '../api/admin';
import type { ClientRelease } from '../types';
import {
  formatDate,
  usePage,
  useMutation,
  usePagination,
  confirmAction,
} from '../composables/useAdmin';
import PageHeading from '../components/PageHeading.vue';

const channel = ref<'stable' | 'beta'>('stable');
const { data, store } = usePage<{ channel: ClientRelease['channel']; releases: ClientRelease[] }>(
  { channel: 'stable', releases: [] },
  async () => {
    const current = channel.value;
    return { channel: current, releases: await api.clientReleases(current) };
  },
);
const releases = computed(() => (data.value.channel === channel.value ? data.value.releases : []));
const { page, size, rows } = usePagination(releases, channel);
const { saving, run, failure } = useMutation();
const dialogVisible = ref(false);
watch(channel, () => {
  void store.refresh();
});
const editing = ref<ClientRelease | null>(null);
const formRef = ref<FormInstance>();
const selectedFile = ref<File | null>(null);
const inspecting = ref(false);
const packageError = ref('');
const packageVersion = ref('');
const fileList = ref<UploadUserFile[]>([]);
const form = reactive({
  version: '',
  minSupportedVersion: '0.0.1-alpha',
  mandatoryAfter: '',
  releaseNotes: '',
});
const isEditing = computed(() => editing.value !== null);
const fileError = computed(
  () =>
    packageError.value ||
    (packageVersion.value && form.version.trim() && packageVersion.value !== form.version.trim()
      ? '更新包版本与发布版本不一致'
      : ''),
);
const dialogTitle = computed(() => (isEditing.value ? '编辑客户端版本' : '创建客户端版本'));
const versionRules = [
  { required: true, message: '请输入版本号', trigger: 'blur' },
  {
    validator: (_rule: unknown, v: string, done: (error?: Error) => void) =>
      done(
        valid(v) === null || !/^\d/.test(v) || v.includes('+') || v.length > 120
          ? new Error('请输入不含构建元数据的 SemVer 版本，例如 1.2.0 或 1.2.0-beta.1')
          : undefined,
      ),
    trigger: 'blur',
  },
];
const rules: FormRules = { version: versionRules, minSupportedVersion: versionRules };
function notes(release: ClientRelease) {
  return release.releaseNotes.length ? release.releaseNotes.join('；') : '—';
}
function openCreate() {
  failure.value = '';
  editing.value = null;
  Object.assign(form, {
    version: '',
    minSupportedVersion: '0.0.1-alpha',
    mandatoryAfter: '',
    releaseNotes: '',
  });
  onFileRemove();
  fileList.value = [];
  dialogVisible.value = true;
}
function openEdit(release: ClientRelease) {
  failure.value = '';
  editing.value = release;
  Object.assign(form, {
    version: release.version,
    minSupportedVersion: release.minSupportedVersion,
    mandatoryAfter: release.mandatoryAfter ?? '',
    releaseNotes: release.releaseNotes.join('\n'),
  });
  onFileRemove();
  fileList.value = [];
  dialogVisible.value = true;
}
async function onFileChange(file: UploadFile) {
  onFileRemove();
  const raw = file.raw;
  if (!raw || !raw.size || raw.size > 64 * 1024 * 1024 || !isUpdateFileName(raw.name)) {
    packageError.value = '请选择不超过 64 MiB 的轻量更新包，不能上传首次安装包';
    return;
  }
  selectedFile.value = raw;
  inspecting.value = true;
  try {
    const header = await raw.slice(0, packageHeaderBytes).arrayBuffer();
    if (selectedFile.value !== raw) return;
    const metadata = readPackageMetadata(new Uint8Array(header));
    if (!metadata || !valid(metadata.version)) {
      packageError.value = '无法识别 Pmman Network 安装包的产品或版本信息';
    } else if (!isUpdatePackage(metadata, metadata.version, compare)) {
      packageError.value = '请选择带有更新标记的轻量更新包，不能上传首次安装包';
    } else {
      packageVersion.value = metadata.version;
    }
  } catch {
    if (selectedFile.value === raw) packageError.value = '无法读取安装包，请移除后重新选择';
  } finally {
    if (selectedFile.value === raw) inspecting.value = false;
  }
}
function onFileRemove() {
  selectedFile.value = null;
  inspecting.value = false;
  packageError.value = '';
  packageVersion.value = '';
}
function buildForm() {
  const data = new FormData();
  data.append('version', form.version.trim());
  data.append('minSupportedVersion', form.minSupportedVersion.trim());
  data.append('mandatoryAfter', form.mandatoryAfter?.trim() ?? '');
  data.append(
    'releaseNotes',
    JSON.stringify(
      form.releaseNotes
        .split('\n')
        .map((line) => line.trim())
        .filter(Boolean),
    ),
  );
  // The server verifies embedded version resources and derives a content-addressed
  // storage name. Keep local filenames (which may contain spaces) out of the request.
  if (selectedFile.value) data.append('package', selectedFile.value, 'pmman-network-update.exe');
  return data;
}
async function save() {
  if (!(await formRef.value?.validate().catch(() => false))) return;
  if (inspecting.value || fileError.value) return;
  if (!isEditing.value && !selectedFile.value) {
    ElMessage.warning('创建版本必须上传轻量更新安装包');
    return;
  }
  if (saving.value) return;
  if (gt(form.minSupportedVersion, form.version)) {
    failure.value = '最低支持版本不能高于发布版本';
    return;
  }
  const notes = form.releaseNotes
    .split('\n')
    .map((v) => v.trim())
    .filter(Boolean);
  if (notes.length > 50 || notes.some((v) => byteLength(v) > 500)) {
    failure.value = '更新日志最多 50 行，每行不超过 500 个 UTF-8 字节';
    return;
  }
  const name = channel.value === 'stable' ? '稳定版' : '测试版';
  if (
    !(await confirmAction(
      `确认签名并发布${name} ${form.version}？本渠道的最高版本将向客户端提供更新。`,
      '签名并发布',
    ))
  )
    return;
  await run(
    () =>
      editing.value
        ? api.editClientRelease(editing.value, buildForm())
        : api.createClientRelease(channel.value, buildForm()),
    `版本 ${form.version} 已保存`,
    () => {
      dialogVisible.value = false;
    },
  );
}
async function remove(release: ClientRelease) {
  if (
    saving.value ||
    !(await confirmAction(
      `删除 ${release.version} 后，客户端将无法再获取该版本。${release.active ? '当前发布将切换至下一个最高版本。' : ''}`,
      '删除',
    ))
  )
    return;
  await run(() => api.deleteClientRelease(release), '版本已删除');
}

const ReleaseColumn = ElTableColumn<ClientRelease>;
</script>

<template>
  <PageHeading title="客户端版本" description="管理版本、更新日志和更新包">
    <el-select v-model="channel" aria-label="发布渠道" :disabled="saving" style="width: 120px">
      <el-option label="稳定版" value="stable" />
      <el-option label="测试版" value="beta" />
    </el-select>

    <el-button
      type="primary"
      :icon="Plus"
      :disabled="saving || store.loading || !!store.error"
      @click="openCreate"
      >创建版本</el-button
    >
  </PageHeading>

  <el-card shadow="never" class="release-card">
    <el-alert
      title="上传用于客户端自更新的轻量安装包。"
      type="info"
      show-icon
      :closable="false"
      class="release-tip"
    />
    <el-table
      v-loading="store.loading"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="version"
      empty-text="暂无已发布版本"
    >
      <ReleaseColumn prop="version" label="版本" min-width="148">
        <template #default="{ row }">
          <span class="release-version">v{{ row.version }}</span>
          <el-tag v-if="row.active" type="success" size="small">当前发布</el-tag>
        </template>
      </ReleaseColumn>
      <ReleaseColumn label="更新日志" min-width="300" show-overflow-tooltip>
        <template #default="{ row }">{{ notes(row) }}</template>
      </ReleaseColumn>
      <ReleaseColumn label="最低支持" prop="minSupportedVersion" width="110" />
      <ReleaseColumn label="强制更新" min-width="170"
        ><template #default="{ row }">{{
          row.mandatoryAfter ? formatDate(row.mandatoryAfter) : '未设置'
        }}</template></ReleaseColumn
      >
      <ReleaseColumn label="安装包" width="180">
        <template #default="{ row }"
          >{{ formatBytes(row.size) }} · {{ row.platform }}/{{ row.arch }}</template
        >
      </ReleaseColumn>
      <ReleaseColumn label="SHA-256" min-width="190" show-overflow-tooltip>
        <template #default="{ row }">
          <span class="release-hash" :title="row.sha256">{{ row.sha256 }}</span>
        </template>
      </ReleaseColumn>
      <ReleaseColumn label="发布时间" width="180">
        <template #default="{ row }">{{ formatDate(row.publishedAt) }}</template>
      </ReleaseColumn>
      <ReleaseColumn label="操作" width="114" fixed="right">
        <template #default="{ row }">
          <el-button link type="primary" :disabled="saving" @click="openEdit(row)">编辑</el-button>
          <el-button
            link
            type="danger"
            :disabled="saving || (row.active && releases.length === 1)"
            :title="row.active && releases.length === 1 ? '请先发布替代版本' : undefined"
            @click="remove(row)"
            >删除</el-button
          >
        </template>
      </ReleaseColumn> </el-table
    ><ListPagination v-model:page="page" v-model:size="size" :total="releases.length" />
  </el-card>

  <el-dialog
    v-model="dialogVisible"
    :title="dialogTitle"
    width="620px"
    destroy-on-close
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    @closed="onFileRemove"
  >
    <el-alert v-if="failure" type="error" :title="failure" :closable="false" />
    <el-form
      ref="formRef"
      :model="form"
      :rules="rules"
      label-position="top"
      :disabled="saving"
      @submit.prevent="save"
    >
      <el-row :gutter="16">
        <el-col :xs="24" :sm="12">
          <el-form-item label="版本号" prop="version">
            <el-input v-model="form.version" placeholder="0.3.0" :disabled="isEditing || saving" />
          </el-form-item>
        </el-col>
        <el-col :xs="24" :sm="12">
          <el-form-item label="最低支持版本" prop="minSupportedVersion">
            <el-input
              v-model="form.minSupportedVersion"
              placeholder="0.0.1-alpha"
              :disabled="saving"
            />
          </el-form-item>
        </el-col>
      </el-row>
      <el-form-item label="强制更新时间（可选）">
        <el-date-picker
          v-model="form.mandatoryAfter"
          value-format="YYYY-MM-DDTHH:mm:ssZ"
          type="datetime"
          placeholder="选择本地生效时间"
        />
      </el-form-item>
      <el-form-item label="更新日志">
        <el-input
          v-model="form.releaseNotes"
          type="textarea"
          :rows="5"
          placeholder="修复连接稳定性问题&#10;优化更新下载体验"
          :disabled="saving"
        />
      </el-form-item>
      <el-form-item
        :label="isEditing ? '替换轻量安装包（可选）' : '轻量安装包（必选）'"
        :error="fileError"
      >
        <el-upload
          v-model:file-list="fileList"
          drag
          action="#"
          accept=".exe"
          :auto-upload="false"
          :limit="1"
          :disabled="saving"
          :on-change="onFileChange"
          :on-remove="onFileRemove"
        >
          <el-icon class="el-icon--upload"><UploadFilled /></el-icon>
          <div class="el-upload__text">拖入 .exe 或 <em>点击选择</em></div>
          <template #tip
            ><div class="el-upload__tip">
              <span v-if="inspecting" role="status">正在检查安装包类型和版本…</span>
              <span v-else>请选择 x64-update.exe 轻量更新包，最大 64 MiB。</span>
            </div></template
          >
        </el-upload>
      </el-form-item>
    </el-form>
    <template #footer>
      <el-button :disabled="saving" @click="dialogVisible = false">取消</el-button>
      <el-button
        type="primary"
        :loading="saving"
        :disabled="inspecting || !!fileError"
        @click="save"
      >
        保存并签名
      </el-button>
    </template>
  </el-dialog>
</template>

<style scoped>
.release-tip {
  margin-bottom: 16px;
}
.release-version {
  margin-right: 8px;
  font-weight: 650;
}
.release-hash {
  display: block;
  overflow: hidden;
  font-family: var(--el-font-family-monospace, monospace);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.el-upload {
  width: 100%;
}
</style>
