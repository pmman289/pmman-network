<script setup lang="ts">
import { ElTableColumn } from 'element-plus';
import { computed, reactive, ref } from 'vue';
import { ArrowDown, Plus, Search } from '@element-plus/icons-vue';
import { type FormInstance, type FormRules } from 'element-plus';
import { api } from '../api/admin';
import { useRouter } from 'vue-router';
import { usernameRules, passwordRules } from '../composables/credentials';
import { useAuthStore } from '../stores/auth';
import {
  capabilityOptions,
  emptyCapabilities,
  type User,
  type CreateUser,
  type Capabilities,
} from '../types';
import {
  usePage,
  usePagination,
  useMutation,
  confirmAction,
  formatDate,
} from '../composables/useAdmin';
import PageHeading from '../components/PageHeading.vue';
import CapabilityForm from '../components/CapabilityForm.vue';
import InvitationPolicyDialog from '../components/InvitationPolicyDialog.vue';
import UserAddressDialog from '../components/UserAddressDialog.vue';
import PolicyEditor from '../components/forwarding/PolicyEditor.vue';
import ListPagination from '../components/ListPagination.vue';
import RowIdentity from '../components/RowIdentity.vue';
import { useTableWidth } from '../composables/useTableWidth';
const addressUser = ref<User | null>(null);
const invitationUser = ref<User | null>(null);
const forwardUser = ref<User | null>(null);
const { data: users, store } = usePage<User[]>([], api.users);
const router = useRouter();
const auth = useAuthStore();
const filters = reactive({ query: '', role: '', status: '' });
const filtered = computed(() =>
  users.value.filter(
    (u) =>
      [
        u.username,
        u.user_id,
        u.leased_ipv4,
        u.leased_ipv6,
        u.address_policy?.ipv4.address,
        u.address_policy?.ipv6.address,
      ]
        .join(' ')
        .toLowerCase()
        .includes(filters.query.trim().toLowerCase()) &&
      (!filters.role || u.role === filters.role) &&
      (!filters.status || String(u.enabled) === filters.status),
  ),
);
const { page, size, rows } = usePagination(filtered, filters);
const { saving, run } = useMutation();
const dialog = ref<'create' | 'capabilities' | 'password' | 'delete' | ''>('');
const target = ref<User | null>(null);
const deleteConfirmation = ref('');
const deleteError = ref('');
function addressSummaries(user: User) {
  return (['ipv4', 'ipv6'] as const).map((family) => {
    const policy = user.address_policy?.[family];
    const active = family === 'ipv4' ? user.leased_ipv4 : user.leased_ipv6;
    const reserved = family === 'ipv4' ? user.reserved_ipv4 : user.reserved_ipv6;
    const mode = policy
      ? { automatic: '自动', pool_fixed: '池内固定', manual: '手动' }[policy.mode]
      : user.address_mode === 'fixed'
        ? '固定'
        : '自动';
    const desired = policy?.address ?? reserved;
    const address = active || desired || '尚未分配';
    return {
      family: family === 'ipv4' ? 'IPv4' : 'IPv6',
      mode,
      address,
      change: desired && active && desired !== active ? desired : null,
    };
  });
}
function isCurrentUser(user: User) {
  return user.user_id === auth.session?.user_id || user.username === auth.session?.username;
}
const enabledAdmins = computed(
  () => users.value.filter((u) => u.role === 'admin' && u.enabled).length,
);
function protectedUser(user: User) {
  return isCurrentUser(user) || (user.enabled && user.role === 'admin' && enabledAdmins.value <= 1);
}
const canDelete = computed(
  () =>
    auth.authenticated &&
    dialog.value === 'delete' &&
    target.value !== null &&
    !protectedUser(target.value) &&
    deleteConfirmation.value === target.value.username,
);
const create = ref<CreateUser>({
  username: '',
  password: '',
  role: 'user',
  ...emptyCapabilities(),
});
const capabilities = ref<Capabilities>(emptyCapabilities());
const passwordForm = reactive({ password: '' });
const formRef = ref<FormInstance>();
const passwordRef = ref<FormInstance>();
const passwordValidation: FormRules = { password: passwordRules };
const createRules: FormRules = {
  password: passwordRules,
  username: usernameRules,
  role: [{ required: true, message: '请选择角色', trigger: 'change' }],
};
function openCreate() {
  create.value = { username: '', password: '', role: 'user', ...emptyCapabilities() };
  dialog.value = 'create';
}
function openCapabilities(user: User) {
  target.value = user;
  const next = emptyCapabilities();
  for (const { key } of capabilityOptions) next[key] = user[key];
  capabilities.value = next;
  dialog.value = 'capabilities';
}
function openPassword(user: User) {
  target.value = user;
  passwordForm.password = '';
  dialog.value = 'password';
}
function openAddressLease(user: User) {
  addressUser.value = user;
}
function closeDialog() {
  dialog.value = '';
  create.value.password = '';
  passwordForm.password = '';
  deleteConfirmation.value = '';
  deleteError.value = '';
}
function openDelete(user: User) {
  if (saving.value || !auth.authenticated || protectedUser(user)) return;
  target.value = { ...user };
  deleteConfirmation.value = '';
  deleteError.value = '';
  dialog.value = 'delete';
}
async function submitDelete() {
  if (saving.value || !canDelete.value || !target.value) return;
  const user = target.value;
  deleteError.value = '';
  await run(
    async () => {
      try {
        await api.deleteUser(user);
      } catch (cause) {
        deleteError.value = cause instanceof Error ? cause.message : '删除账号失败，请重试';
        throw cause;
      }
    },
    `账号 ${user.username} 已删除`,
    closeDialog,
  );
}
async function submitCreate() {
  if (!(await formRef.value?.validate().catch(() => false))) return;
  await run(() => api.createUser({ ...create.value }), '用户创建成功', closeDialog);
}
async function submitCapabilities() {
  const user = target.value;
  if (
    !user ||
    !(await confirmAction(`保存 ${user.username} 的能力授权？移除正在使用的能力会撤销对应连接。`))
  )
    return;
  await run(() => api.capabilities(user, { ...capabilities.value }), '能力授权已更新', closeDialog);
}
async function submitPassword() {
  if (!target.value || !(await passwordRef.value?.validate().catch(() => false))) return;
  const user = target.value;
  if (
    !(await confirmAction(
      `重置 ${user.username} 的密码会注销此账号的所有会话，${user.role === 'admin' ? '下次进入控制台时需要更改密码' : '下次登录请使用新密码，建议尽快修改'}。确认重置？`,
    ))
  )
    return;
  await run(() => api.password(user, passwordForm.password), '密码已重置', closeDialog);
}
function handleAction(command: string, user: User) {
  if (command === 'address') openAddressLease(user);
  if (command === 'forward') forwardUser.value = user;
  if (command === 'invitation') invitationUser.value = user;
  if (command === 'password') {
    if (isCurrentUser(user)) void router.push('/account');
    else openPassword(user);
  }
  if (command === 'status') void toggleStatus(user);
  if (command === 'delete') openDelete(user);
}
async function toggleStatus(user: User) {
  if (saving.value || protectedUser(user)) return;
  if (
    !(await confirmAction(
      user.enabled
        ? `禁用用户 ${user.username}？该用户的活动连接将被撤销。`
        : `启用用户 ${user.username}？`,
    ))
  )
    return;
  await run(() => api.userStatus(user, !user.enabled), '用户状态已更新');
}

const { width, compact, narrow } = useTableWidth(942, 650);
const inlineStatus = computed(() => width.value < 420);
const showCapabilities = computed(() => width.value >= 828);
const UserColumn = ElTableColumn<User>;
</script>
<template>
  <PageHeading title="用户管理" description="管理账户、访问权限和地址策略"
    ><el-button
      type="primary"
      :icon="Plus"
      :disabled="saving || !store.updatedAt"
      @click="openCreate"
      >新建用户</el-button
    ></PageHeading
  >
  <el-card shadow="never">
    <div class="filter-bar">
      <el-input
        v-model="filters.query"
        :prefix-icon="Search"
        placeholder="搜索用户名、ID 或租约地址"
        aria-label="搜索用户名"
        clearable
      /><el-select v-model="filters.role" placeholder="全部角色" aria-label="用户角色" clearable
        ><el-option label="管理员" value="admin" /><el-option
          label="普通用户"
          value="user" /></el-select
      ><el-select v-model="filters.status" placeholder="全部状态" aria-label="用户状态" clearable
        ><el-option label="已启用" value="true" /><el-option
          label="已禁用"
          value="false" /></el-select
      ><el-button @click="Object.assign(filters, { query: '', role: '', status: '' })"
        >重置</el-button
      >
    </div>
    <el-table
      ref="table"
      v-loading="store.loading && !store.updatedAt"
      :scrollbar-tabindex="0"
      :data="rows"
      row-key="user_id"
      empty-text="暂无符合条件的用户"
    >
      <UserColumn v-if="compact" type="expand" width="36">
        <template #default="{ row }">
          <el-descriptions :column="1" :label-width="60" size="small" class="user-summary">
            <el-descriptions-item label="账号">{{ row.username }}</el-descriptions-item>
            <el-descriptions-item label="用户 ID">{{ row.user_id }}</el-descriptions-item>
            <el-descriptions-item v-if="!showCapabilities" label="能力授权">{{
              capabilityOptions
                .filter((o) => row[o.key])
                .map((o) => o.label)
                .join('、') || '仅内部网络'
            }}</el-descriptions-item>
            <template v-if="narrow">
              <el-descriptions-item
                v-for="summary in addressSummaries(row)"
                :key="summary.family"
                :label="summary.family"
              >
                {{ summary.mode }} <code>{{ summary.address }}</code>
                <div v-if="summary.change" class="cell-secondary">
                  下次连接 {{ summary.change }}
                </div>
              </el-descriptions-item>
            </template>
            <el-descriptions-item label="创建时间">{{
              formatDate(row.created_at)
            }}</el-descriptions-item>
          </el-descriptions>
        </template>
      </UserColumn>
      <UserColumn label="用户名" :min-width="inlineStatus ? 96 : 170">
        <template #default="{ row }">
          <RowIdentity class="user-identity" :name="row.username">
            <span :class="{ 'admin-role': row.role === 'admin' }">
              {{ row.role === 'admin' ? '管理员' : '普通用户' }}
            </span>
            <el-tag v-if="inlineStatus" :type="row.enabled ? 'success' : 'info'" size="small">
              {{ row.enabled ? '已启用' : '已禁用' }}
            </el-tag>
          </RowIdentity>
        </template>
      </UserColumn>
      <UserColumn v-if="!inlineStatus" label="状态" width="90">
        <template #default="{ row }">
          <el-tag :type="row.enabled ? 'success' : 'info'">
            {{ row.enabled ? '已启用' : '已禁用' }}
          </el-tag>
        </template>
      </UserColumn>
      <UserColumn v-if="showCapabilities" label="能力授权" min-width="174">
        <template #default="{ row }">
          <div class="tag-group">
            <el-tag
              v-for="option in capabilityOptions.filter((o) => row[o.key])"
              :key="option.key"
              size="small"
              type="info"
              effect="plain"
              >{{ option.label }}</el-tag
            ><span v-if="!capabilityOptions.some((o) => row[o.key])" class="muted">仅内部网络</span>
          </div>
        </template>
      </UserColumn>
      <UserColumn v-if="!narrow" label="地址分配" min-width="234">
        <template #default="{ row }">
          <div class="address-list">
            <template v-for="summary in addressSummaries(row)" :key="summary.family">
              <span>{{ summary.family }}</span>
              <span>{{ summary.mode }}</span>
              <code>{{ summary.address }}</code>
              <div v-if="summary.change">下次连接 {{ summary.change }}</div>
            </template>
          </div>
        </template>
      </UserColumn>
      <UserColumn v-if="!compact" label="创建时间" min-width="148">
        <template #default="{ row }">{{ formatDate(row.created_at) }}</template>
      </UserColumn>
      <UserColumn
        label="操作"
        :fixed="inlineStatus ? false : 'right'"
        :width="inlineStatus ? 110 : 120"
      >
        <template #default="{ row }">
          <div class="row-actions">
            <el-button link type="primary" :disabled="saving" @click="openCapabilities(row)"
              >授权</el-button
            >
            <el-dropdown
              trigger="click"
              :disabled="saving"
              @command="(command: string) => handleAction(command, row)"
            >
              <el-button link type="primary" :aria-label="`更多操作 · ${row.username}`">
                更多<el-icon aria-hidden="true"><ArrowDown /></el-icon>
              </el-button>
              <template #dropdown
                ><el-dropdown-menu>
                  <el-dropdown-item command="address">地址租约</el-dropdown-item>
                  <el-dropdown-item command="invitation">邀请授权</el-dropdown-item>
                  <el-dropdown-item v-if="row.role === 'user'" command="forward"
                    >转发授权</el-dropdown-item
                  >
                  <el-dropdown-item command="password">{{
                    isCurrentUser(row) ? '修改密码' : '重置密码'
                  }}</el-dropdown-item>
                  <el-dropdown-item divided command="status" :disabled="protectedUser(row)">{{
                    row.enabled ? '禁用' : '启用'
                  }}</el-dropdown-item>
                  <el-dropdown-item command="delete" :disabled="protectedUser(row)"
                    >删除账号</el-dropdown-item
                  >
                </el-dropdown-menu></template
              >
            </el-dropdown>
          </div>
        </template>
      </UserColumn> </el-table
    ><ListPagination v-model:page="page" v-model:size="size" :total="filtered.length" />
  </el-card>
  <el-dialog
    :model-value="dialog === 'create'"
    title="新建用户"
    width="560px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    destroy-on-close
    @close="closeDialog"
  >
    <el-form
      ref="formRef"
      :disabled="saving"
      :model="create"
      :rules="createRules"
      label-position="top"
      @submit.prevent="submitCreate"
      ><el-form-item label="用户名" prop="username"
        ><el-input v-model="create.username" maxlength="64" autocomplete="off" /></el-form-item
      ><el-form-item label="初始密码" prop="password"
        ><el-input
          v-model="create.password"
          type="password"
          show-password
          autocomplete="new-password"
          maxlength="256" /></el-form-item
      ><el-form-item label="角色" prop="role"
        ><el-select v-model="create.role"
          ><el-option label="普通用户" value="user" /><el-option
            label="管理员"
            value="admin" /></el-select></el-form-item
      ><el-form-item label="能力授权"
        ><CapabilityForm v-model="create" />
        <div class="form-help">未授权其他能力时，用户仅可访问内网。</div></el-form-item
      ></el-form
    >
    <template #footer
      ><el-button :disabled="saving" @click="closeDialog">取消</el-button
      ><el-button type="primary" :loading="saving" @click="submitCreate"
        >创建用户</el-button
      ></template
    >
  </el-dialog>
  <el-dialog
    :model-value="dialog === 'capabilities'"
    :title="`能力授权 · ${target?.username ?? ''}`"
    width="520px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    @close="closeDialog"
    ><el-alert title="变更网络权限可能影响当前连接" type="warning" show-icon :closable="false" />
    <div class="capability-editor">
      <CapabilityForm v-model="capabilities" :disabled="saving" />
    </div>
    <template #footer
      ><el-button :disabled="saving" @click="closeDialog">取消</el-button
      ><el-button type="primary" :loading="saving" @click="submitCapabilities"
        >保存授权</el-button
      ></template
    ></el-dialog
  >
  <el-dialog
    :model-value="dialog === 'password'"
    :title="`重置密码 · ${target?.username ?? ''}`"
    width="480px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    destroy-on-close
    @close="closeDialog"
    ><el-form
      ref="passwordRef"
      :disabled="saving"
      :model="passwordForm"
      :rules="passwordValidation"
      label-position="top"
      @submit.prevent="submitPassword"
      ><el-form-item label="新密码" prop="password"
        ><el-input
          v-model="passwordForm.password"
          type="password"
          show-password
          autocomplete="new-password" /></el-form-item></el-form
    ><template #footer
      ><el-button :disabled="saving" @click="closeDialog">取消</el-button
      ><el-button type="primary" :loading="saving" @click="submitPassword"
        >确认重置</el-button
      ></template
    ></el-dialog
  >
  <el-dialog
    :model-value="dialog === 'delete'"
    :title="`删除账号 · ${target?.username ?? ''}`"
    width="520px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    destroy-on-close
    @close="closeDialog"
  >
    <el-alert type="warning" show-icon :closable="false" title="删除账号无法撤销">
      将永久删除账号「{{
        target?.username
      }}」，撤销设备及邀请码，节点确认清理后释放地址租约与端口映射；邀请历史记录保留。
    </el-alert>
    <el-form label-position="top" :disabled="saving" @submit.prevent="submitDelete">
      <el-form-item :label="`请输入用户名 ${target?.username ?? ''} 以确认删除`" required>
        <el-input
          v-model="deleteConfirmation"
          placeholder="请输入完整用户名（区分大小写）"
          autocomplete="off"
          :aria-label="`输入用户名 ${target?.username ?? ''} 确认删除`"
        />
      </el-form-item>
    </el-form>
    <el-alert v-if="deleteError" :title="deleteError" type="error" show-icon :closable="false" />
    <template #footer>
      <el-button :disabled="saving" @click="closeDialog">取消</el-button>
      <el-button
        type="danger"
        :disabled="saving || !canDelete"
        :loading="saving"
        @click="submitDelete"
      >
        确认删除账号
      </el-button>
    </template>
  </el-dialog>
  <PolicyEditor v-if="forwardUser" :user="forwardUser" @close="forwardUser = null" />
  <InvitationPolicyDialog :user="invitationUser" @close="invitationUser = null" />
  <UserAddressDialog :user="addressUser" @close="addressUser = null" />
</template>

<style scoped>
.admin-role {
  color: var(--el-color-primary);
  font-weight: 600;
}
.address-list {
  display: grid;
  grid-template-columns: auto auto 1fr;
  align-items: baseline;
  gap: 2px 9px;
  color: var(--muted);
  font-size: 12px;
}
.address-list code {
  color: var(--ink);
}
.address-list > div {
  grid-column: 2 / -1;
}
</style>
