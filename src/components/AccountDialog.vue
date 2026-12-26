<script setup lang="ts">
import { computed, ref, watch } from "vue";
import {
  ChevronRight,
  KeyRound,
  LoaderCircle,
  LogOut,
  UserPlus,
  UserRound,
} from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { validateNewPassword } from "../utils/network";
import ClientDialog from "./ClientDialog.vue";
import InvitationPanel from "./InvitationPanel.vue";
import StatusNotice from "./StatusNotice.vue";

const {
  status,
  operation,
  busy,
  notice,
  connected,
  panel,
  logout,
  changePassword,
  unavailable,
} = useClient();
const current = ref("");
const password = ref("");
const confirm = ref("");
const validation = ref("");
const feedback = ref("");
const saving = computed(() => operation.value === "change_password");
const pending = computed(
  () =>
    saving.value ||
    operation.value === "logout" ||
    operation.value === "invitation_request",
);
const title = computed(() =>
  panel.value === "password"
    ? "修改密码"
    : panel.value === "invitations"
      ? "邀请用户"
      : "网络账户",
);
function reset() {
  current.value = password.value = confirm.value = validation.value = "";
}
watch(panel, reset);
async function submit() {
  if (busy.value) return;
  validation.value = validateNewPassword(password.value, confirm.value);
  if (validation.value) return;
  if (await changePassword(current.value, password.value)) {
    feedback.value = status.value.message.startsWith("密码已修改")
      ? status.value.message
      : "密码已修改。";
    panel.value = "account";
  }
}
</script>

<template>
  <ClientDialog
    :title="title"
    :close-label="panel === 'invitations' ? '关闭邀请窗口' : '关闭账户窗口'"
    :pending="pending"
    :wide="panel === 'invitations'"
  >
    <StatusNotice
      v-if="unavailable"
      kind="warning"
      :text="unavailable"
      summary-text="等待后台服务恢复。"
    />
    <InvitationPanel v-if="panel === 'invitations'" />
    <template v-else>
      <StatusNotice
        v-if="notice?.kind === 'error'"
        :text="notice.text"
        closable
        @close="notice = null"
      />
      <form
        v-if="panel === 'password'"
        id="password-change"
        class="stack"
        @submit.prevent="submit"
      >
        <p>修改后当前连接不会中断，下次登录请使用新密码。</p>
        <div class="field">
          <label for="account-current-password">当前密码</label>
          <input
            id="account-current-password"
            v-model="current"
            type="password"
            autocomplete="current-password"
            required
            :disabled="busy"
          />
        </div>
        <div class="field">
          <label for="account-new-password">新密码</label>
          <input
            id="account-new-password"
            v-model="password"
            type="password"
            autocomplete="new-password"
            required
            :disabled="busy"
          />
        </div>
        <div class="field">
          <label for="account-confirm-password">确认新密码</label>
          <input
            id="account-confirm-password"
            v-model="confirm"
            type="password"
            autocomplete="new-password"
            required
            :disabled="busy"
          />
        </div>
        <p v-if="validation" class="form-error" role="alert">
          {{ validation }}
        </p>
      </form>
      <template v-else>
        <div class="line identity">
          <span class="avatar"><UserRound :size="20" /></span>
          <div>
            <strong>{{ status.username }}</strong
            ><small>{{
              status.role === "admin" ? "管理员账户" : "网络账户"
            }}</small>
          </div>
        </div>
        <StatusNotice
          v-if="feedback"
          :kind="feedback.includes('无法') ? 'warning' : 'info'"
          :text="feedback"
          closable
          @close="feedback = ''"
        />
        <div class="rows account-actions">
          <button
            :disabled="busy"
            @click="
              feedback = '';
              panel = 'password';
            "
          >
            <KeyRound :size="17" />修改密码<ChevronRight :size="16" />
          </button>
          <button
            :disabled="busy"
            @click="
              feedback = '';
              panel = 'invitations';
            "
          >
            <UserPlus :size="17" />邀请用户<ChevronRight :size="16" />
          </button>
        </div>
        <p>
          {{
            connected
              ? "退出登录会断开当前网络连接并清理隧道。"
              : "退出后需要重新登录才能连接内网。"
          }}
        </p>
      </template>
    </template>
    <template #footer>
      <template v-if="panel === 'account'">
        <button class="button" :disabled="pending" @click="panel = null">
          取消
        </button>
        <button class="button danger" :disabled="busy" @click="logout">
          <LoaderCircle
            v-if="operation === 'logout'"
            :size="16"
            class="spin"
          /><LogOut v-else :size="16" />
          {{ operation === "logout" ? "正在退出…" : "退出登录" }}
        </button>
      </template>
      <template v-else-if="panel === 'password'">
        <button class="button" :disabled="pending" @click="panel = 'account'">
          取消
        </button>
        <button
          type="submit"
          form="password-change"
          class="button primary"
          :disabled="busy"
        >
          <LoaderCircle v-if="saving" :size="15" class="spin" />{{
            saving ? "正在保存…" : "保存新密码"
          }}
        </button>
      </template>
      <button
        v-else
        class="button"
        :disabled="pending"
        @click="panel = 'account'"
      >
        返回账户
      </button>
    </template>
  </ClientDialog>
</template>
