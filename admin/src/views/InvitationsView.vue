<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { ElMessage, ElTableColumn } from 'element-plus';
import { Plus } from '@element-plus/icons-vue';
import { invitationApi } from '../api/invitations';
import { api } from '../api/admin';
import { useTableWidth } from '../composables/useTableWidth';
import {
  confirmAction,
  formatDate,
  usePage,
  useMutation,
  messageOf,
} from '../composables/useAdmin';
import type { PortForwardEntry } from '../types';
import {
  emptyInvitationGrant,
  cloneInvitation,
  grantSummary,
  invitationStates,
  type Invitation,
  type InvitationRegistration,
  type InvitationQuery,
  type CreatedInvitation,
  type InvitationPage,
} from '../../../shared/invitations';
import PageHeading from '../components/PageHeading.vue';
import InvitationGrantForm from '../components/InvitationGrantForm.vue';
import InvitationGrantDetails from '../components/InvitationGrantDetails.vue';
import ListPagination from '../components/ListPagination.vue';
const { records } = defineProps<{ records?: boolean }>();
const { compact, narrow } = useTableWidth(records ? 666 : 950, records ? 470 : 510);
const CommonColumn = ElTableColumn<Invitation | InvitationRegistration>;
const CodeColumn = ElTableColumn<Invitation>;
const filters = ref<InvitationQuery>({});
const query = ref<InvitationQuery>({});
const page = ref(1);
const size = ref(20);
const { data, store } = usePage<InvitationPage<Invitation | InvitationRegistration>>(
  { items: [], total: 0, page: 1, page_size: 20 },
  () => {
    const q = { ...query.value, page: page.value, page_size: size.value };
    return records ? invitationApi.registrations(q) : invitationApi.list(q);
  },
);
const { saving, failure, run } = useMutation();
const opening = ref(false);
const dialog = ref(false);
const editing = ref<Invitation | null>(null);
const grant = ref(emptyInvitationGrant());
const kind = ref<'single' | 'unlimited'>('single');
const note = ref('');
const expiry = ref<string | null>(null);
const entries = ref<PortForwardEntry[]>([]);
const created = ref<CreatedInvitation | null>(null);
const grantForm = ref<InstanceType<typeof InvitationGrantForm>>();
const canGrant = computed(() => !editing.value || editing.value.source === 'admin');
const url = computed(() =>
  created.value ? new URL(created.value.registration_path, window.location.origin).href : '',
);
watch(size, () => {
  page.value = 1;
});
watch([query, page, size], () => {
  void store.refresh();
});
function search(reset = false) {
  if (reset) filters.value = {};
  const { since, until } = filters.value;
  if (since && until && Date.parse(since) > Date.parse(until)) {
    ElMessage.error('结束时间不得早于开始时间');
    return;
  }
  page.value = 1;
  query.value = { ...filters.value };
}
async function open(row?: Invitation) {
  if (opening.value || saving.value) return;
  opening.value = true;
  editing.value = row ?? null;
  grant.value = cloneInvitation(row?.grant ?? emptyInvitationGrant());
  kind.value = row?.kind ?? 'single';
  note.value = row?.note ?? '';
  expiry.value = row?.expires_at ?? null;
  failure.value = '';
  try {
    entries.value = canGrant.value ? await api.portForwardEntries() : [];
    dialog.value = true;
  } catch (error) {
    ElMessage.error(messageOf(error, '读取入口失败'));
  } finally {
    opening.value = false;
  }
}
async function save() {
  if (saving.value || !dialog.value) return;
  if (canGrant.value && !grantForm.value?.valid()) {
    failure.value = '请先修正受邀权限设置';
    return;
  }
  if (expiry.value && !(Date.parse(expiry.value) > Date.now())) {
    failure.value = '到期时间必须晚于当前时间';
    return;
  }
  const current = editing.value;
  if (
    current &&
    !(await confirmAction('保存后，未兑换的邀请码将按新设置注册，已注册用户不受影响。确认保存？'))
  )
    return;
  const fields = { note: note.value, expires_at: expiry.value || null };
  if (current) {
    await run(
      () =>
        invitationApi.edit(current.id, {
          ...fields,
          grant: current.source === 'admin' ? cloneInvitation(grant.value) : undefined,
        }),
      '邀请码已保存',
      () => {
        dialog.value = false;
      },
    );
  } else {
    await run(
      () =>
        invitationApi.create({ ...fields, kind: kind.value, grant: cloneInvitation(grant.value) }),
      '邀请码已创建',
      (result) => {
        created.value = result;
        dialog.value = false;
      },
    );
  }
}
async function revoke(row: Invitation) {
  if (
    saving.value ||
    !(await confirmAction(
      `撤销前缀为「${row.prefix}」的邀请码？此操作不可恢复，已注册用户不受影响。`,
      '撤销',
    ))
  )
    return;
  await run(() => invitationApi.revoke(row.id), '邀请码已撤销');
}
async function copy(value: string) {
  try {
    await navigator.clipboard.writeText(value);
    ElMessage.success('已复制');
  } catch {
    ElMessage.warning('复制失败，请手动选择文本复制');
  }
}
</script>
<template>
  <PageHeading
    :title="records ? '邀请记录' : '邀请码'"
    :description="
      records
        ? '展开注册记录，核对注册时授予的实际权限。'
        : '管理单次或无限次邀请码，展开查看受邀权限。'
    "
  >
    <el-button
      v-if="!records"
      type="primary"
      :icon="Plus"
      :loading="opening && !editing"
      :disabled="saving || opening"
      @click="open()"
      >创建邀请码</el-button
    >
  </PageHeading>
  <el-card shadow="never">
    <el-form class="filter-bar invitations" @submit.prevent="search()">
      <el-input
        v-model.trim="filters.inviter"
        clearable
        aria-label="邀请人"
        placeholder="邀请人用户名"
      />
      <el-input
        v-if="records"
        v-model.trim="filters.username"
        clearable
        aria-label="注册用户"
        placeholder="注册用户名"
      />
      <template v-else>
        <el-select v-model="filters.kind" clearable aria-label="邀请码类型" placeholder="全部类型"
          ><el-option label="单次" value="single" /><el-option label="无限次" value="unlimited"
        /></el-select>
        <el-select v-model="filters.state" clearable aria-label="邀请码状态" placeholder="全部状态"
          ><el-option
            v-for="(label, key) in invitationStates"
            :key="key"
            :label="label"
            :value="key"
        /></el-select>
      </template>
      <el-date-picker
        v-model="filters.since"
        type="datetime"
        value-format="YYYY-MM-DDTHH:mm:ssZ"
        aria-label="开始时间"
        placeholder="开始时间"
      />
      <el-date-picker
        v-model="filters.until"
        type="datetime"
        value-format="YYYY-MM-DDTHH:mm:ssZ"
        aria-label="结束时间"
        placeholder="结束时间"
      />
      <el-button native-type="submit" type="primary" :loading="store.loading">查询</el-button
      ><el-button @click="search(true)">重置</el-button>
    </el-form>
    <el-table
      ref="table"
      v-loading="store.loading"
      :scrollbar-tabindex="0"
      :data="data.items"
      row-key="id"
      empty-text="暂无记录"
    >
      <CommonColumn type="expand" width="36">
        <template #default="{ row }">
          <el-descriptions :column="1" :label-width="68" size="small">
            <el-descriptions-item label="邀请人">{{ row.inviter_username }}</el-descriptions-item>
            <el-descriptions-item v-if="'username' in row" label="注册用户">{{
              row.username
            }}</el-descriptions-item>
            <el-descriptions-item
              v-if="records ? narrow : compact"
              :label="records ? '注册时间' : '创建时间'"
            >
              {{ formatDate(row.created_at) }}
            </el-descriptions-item>
            <template v-if="'kind' in row">
              <el-descriptions-item v-if="narrow" label="类型">
                {{ row.source === 'admin' ? '管理员码' : '用户码' }}，已使用 {{ row.use_count }} 次
              </el-descriptions-item>
              <el-descriptions-item v-if="compact" label="到期时间">
                {{ row.expires_at ? formatDate(row.expires_at) : '长期有效' }}
              </el-descriptions-item>
              <el-descriptions-item v-if="row.note" label="备注">{{
                row.note
              }}</el-descriptions-item>
            </template>
          </el-descriptions>
          <InvitationGrantDetails
            class="expanded-grant"
            :grant="row.grant"
            :revision="row.policy_revision"
          />
        </template>
      </CommonColumn>
      <CommonColumn
        :label="narrow ? '邀请码前缀' : '邀请码前缀 / 邀请人'"
        :min-width="narrow ? 106 : 152"
      >
        <template #default="{ row }">
          <code>{{ row.prefix }}</code>
          <div v-if="!narrow">
            <el-text truncated size="small" type="info">{{ row.inviter_username }}</el-text>
          </div>
          <div v-else-if="'state' in row" class="cell-secondary">
            <el-tag size="small" :type="row.state === 'available' ? 'success' : 'info'">{{
              invitationStates[row.state]
            }}</el-tag>
            {{ row.kind === 'unlimited' ? '无限次' : '单次' }}
          </div>
        </template>
      </CommonColumn>
      <CommonColumn
        v-if="records"
        prop="username"
        label="注册用户"
        min-width="112"
        show-overflow-tooltip
      />
      <template v-else-if="!narrow">
        <CodeColumn label="类型 / 使用次数" width="124"
          ><template #default="{ row }"
            >{{ row.kind === 'unlimited' ? '无限次' : '单次' }}
            <div class="cell-secondary">
              {{ row.source === 'admin' ? '管理员码' : '用户码' }} · {{ row.use_count }} 次
            </div></template
          ></CodeColumn
        >
        <CodeColumn label="状态" width="86"
          ><template #default="{ row }"
            ><el-tag :type="row.state === 'available' ? 'success' : 'info'">{{
              invitationStates[row.state]
            }}</el-tag></template
          ></CodeColumn
        >
      </template>
      <CommonColumn v-if="!compact" label="受邀权限" min-width="186" show-overflow-tooltip
        ><template #default="{ row }">{{ grantSummary(row.grant) }}</template></CommonColumn
      >
      <CommonColumn
        v-if="records ? !narrow : !compact"
        :label="records ? '注册时间' : '创建 / 到期时间'"
        min-width="162"
      >
        <template #default="{ row }">
          {{ formatDate(row.created_at) }}
          <div v-if="'expires_at' in row" class="cell-secondary">
            {{ row.expires_at ? formatDate(row.expires_at) : '长期有效' }}
          </div>
        </template>
      </CommonColumn>
      <CodeColumn
        v-if="!records && !compact"
        prop="note"
        label="备注"
        min-width="94"
        show-overflow-tooltip
      />
      <CodeColumn v-if="!records" label="操作" :fixed="narrow ? false : 'right'" width="104">
        <template #default="{ row }">
          <el-button
            link
            type="primary"
            :disabled="saving || opening || ['used', 'revoked'].includes(row.state)"
            @click="open(row)"
            >编辑</el-button
          >
          <el-button
            link
            type="danger"
            :disabled="saving || opening || ['used', 'revoked'].includes(row.state)"
            @click="revoke(row)"
            >撤销</el-button
          >
        </template>
      </CodeColumn>
    </el-table>
    <ListPagination
      v-model:page="page"
      v-model:size="size"
      :total="data.total"
      :sizes="[20, 50, 100]"
    />
  </el-card>
  <el-dialog
    v-model="dialog"
    class="invitation-editor"
    :title="editing ? '编辑邀请码' : '创建邀请码'"
    width="660px"
    :close-on-click-modal="false"
    :show-close="!saving"
    :close-on-press-escape="!saving"
  >
    <el-alert v-if="failure" type="error" :title="failure" :closable="false" /><el-form
      label-position="top"
      :disabled="saving"
      @submit.prevent="save"
      ><el-form-item label="类型"
        ><el-select v-model="kind" :disabled="!!editing"
          ><el-option label="单次" value="single" /><el-option
            label="无限次"
            value="unlimited" /></el-select
      ></el-form-item>
      <el-form-item label="到期时间"
        ><el-date-picker
          v-model="expiry"
          type="datetime"
          value-format="YYYY-MM-DDTHH:mm:ssZ"
          placeholder="留空表示长期有效" /></el-form-item
      ><el-form-item label="备注"
        ><el-input v-model="note" maxlength="200" show-word-limit
      /></el-form-item>
      <InvitationGrantForm
        v-if="canGrant"
        ref="grantForm"
        v-model="grant"
        :entries="entries"
      /><el-alert
        v-else
        title="受邀权限由邀请人的邀请授权决定"
        type="info"
        :closable="false"
      /> </el-form
    ><template #footer
      ><el-button :disabled="saving" @click="dialog = false">取消</el-button
      ><el-button type="primary" :loading="saving" @click="save">保存</el-button></template
    >
  </el-dialog>

  <el-dialog
    :model-value="!!created"
    title="邀请码已创建"
    width="560px"
    :close-on-click-modal="false"
    destroy-on-close
    @close="created = null"
  >
    <el-alert title="完整邀请码仅显示一次，请复制并妥善保管" type="warning" :closable="false" />
    <el-form label-position="top">
      <el-form-item label="完整邀请码">
        <el-input
          :model-value="created?.code"
          readonly
          type="password"
          show-password
          autocomplete="off"
          ><template #append
            ><el-button @click="copy(created?.code ?? '')">复制邀请码</el-button></template
          ></el-input
        >
      </el-form-item>
      <el-form-item label="注册链接">
        <el-input :model-value="url" readonly type="password" show-password autocomplete="off"
          ><template #append><el-button @click="copy(url)">复制链接</el-button></template></el-input
        >
      </el-form-item>
    </el-form>
    <template #footer><el-button type="primary" @click="created = null">关闭</el-button></template>
  </el-dialog>
</template>
<style scoped>
.expanded-grant.invitation-grant-details {
  margin: 8px 0 0;
}
.invitations > .el-input {
  width: 174px;
}
.invitations > .el-select {
  width: 122px;
}
.invitations :deep(.el-date-editor.el-input) {
  width: 194px;
}
@media (max-width: 660px) {
  .invitations > .el-input,
  .invitations :deep(.el-date-editor.el-input) {
    width: 100%;
  }
}
</style>
