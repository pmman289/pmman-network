<script setup lang="ts">
import { nextTick, ref } from "vue";
import {
  Eye,
  EyeOff,
  LoaderCircle,
  ArrowRight,
  UserRound,
  LockKeyhole,
} from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { restoreFormFocus } from "../../shared/ui/formFocus";
import RegistrationForm from "../components/RegistrationForm.vue";
import StatusNotice from "../components/StatusNotice.vue";

const {
  busy,
  operation,
  notice,
  unavailable,
  refresh,
  login,
  status,
  canConnect,
  toggleConnection,
} = useClient();
const username = ref("");
const password = ref("");
const field = ref<HTMLInputElement>();
const show = ref(false);
const registration = ref(false);
async function switchForm(register: boolean) {
  password.value = "";
  show.value = false;
  notice.value = null;
  registration.value = register;
  await nextTick();
  document.getElementById(register ? "register-code" : "username")?.focus();
}
async function registered(name: string) {
  username.value = name;
  await switchForm(false);
  notice.value = { kind: "info", text: "注册成功，请登录。" };
  field.value?.focus();
}
async function submit() {
  if (busy.value || !username.value.trim() || !password.value) return;
  show.value = false;
  const encoder = new TextEncoder();
  if (
    encoder.encode(username.value.trim()).length > 64 ||
    encoder.encode(password.value).length > 256
  ) {
    notice.value = {
      kind: "error",
      text: "用户名最多 64 字节，密码最多 256 字节。",
    };
    return;
  }
  const previous = document.activeElement;
  if (await login(username.value, password.value)) password.value = "";
  else await restoreFormFocus(previous);
}
</script>

<template>
  <section class="auth-view" aria-labelledby="auth-title">
    <div :key="registration ? 'register' : 'login'" class="section-heading">
      <h1 id="auth-title">{{ registration ? "使用邀请码注册" : "登录" }}</h1>
      <p>
        {{
          registration
            ? "创建网络账户，注册成功后返回登录。"
            : "使用网络账户访问已授权的内部资源。"
        }}
      </p>
    </div>
    <div v-if="unavailable" class="stack">
      <StatusNotice
        kind="warning"
        :text="unavailable"
        summary-text="暂时无法联系后台服务。"
      />
      <button class="link" @click="refresh">重新同步</button>
    </div>
    <div v-if="status.cleanupPending" class="stack">
      <StatusNotice
        kind="warning"
        text="上次连接的本机资源尚未清理完成。请先清理隧道和路由，再登录账户。"
      />
      <button
        type="button"
        class="button primary"
        :disabled="!canConnect"
        @click="toggleConnection"
      >
        {{ operation === "disconnect" ? "正在清理…" : "重试清理" }}
      </button>
    </div>
    <RegistrationForm
      v-else-if="registration"
      @registered="registered"
      @cancel="switchForm(false)"
    />
    <form v-else class="stack auth-form" @submit.prevent="submit">
      <div class="field">
        <label for="username">用户名</label>
        <div class="login-field">
          <UserRound :size="18" />
          <input
            id="username"
            v-model="username"
            name="username"
            autocomplete="username"
            required
            :disabled="operation === 'login'"
            placeholder="输入用户名"
          />
        </div>
      </div>
      <div class="field">
        <label for="password">密码</label>
        <div class="secret-input login-field">
          <LockKeyhole :size="18" />
          <input
            id="password"
            ref="field"
            v-model="password"
            name="password"
            :type="show ? 'text' : 'password'"
            autocomplete="current-password"
            required
            :disabled="operation === 'login'"
            placeholder="输入密码"
          />
          <button
            type="button"
            class="icon-button"
            :aria-pressed="show"
            :aria-label="show ? '隐藏密码' : '显示密码'"
            :disabled="operation === 'login'"
            @click="show = !show"
          >
            <EyeOff v-if="show" :size="18" /><Eye v-else :size="18" />
          </button>
        </div>
      </div>
      <StatusNotice
        v-if="notice"
        :text="notice.text"
        :kind="notice.kind"
        closable
        @close="notice = null"
      />
      <button
        type="submit"
        class="button primary large"
        :disabled="busy || !username.trim() || !password"
      >
        <LoaderCircle v-if="operation === 'login'" :size="18" class="spin" />
        {{ operation === "login" ? "正在登录…" : "登录"
        }}<ArrowRight v-if="operation !== 'login'" :size="17" />
      </button>
      <div class="spread auth-links">
        <button
          type="button"
          class="link"
          :disabled="busy"
          @click="switchForm(true)"
        >
          使用邀请码注册
        </button>
        <small>忘记密码请联系管理员</small>
      </div>
    </form>
  </section>
</template>
