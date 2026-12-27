<script setup lang="ts">
import { ref } from "vue";
import { ArrowLeft, LoaderCircle } from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { restoreFormFocus } from "../../shared/ui/formFocus";
import { errorText, registrationNameError } from "../utils/presentation";
import { validateNewPassword } from "../utils/network";
import StatusNotice from "./StatusNotice.vue";

const { busy, operation, invitationRequest } = useClient();
const emit = defineEmits<{ registered: [username: string]; cancel: [] }>();
const code = ref("");
const name = ref("");
const password = ref("");
const confirm = ref("");
const error = ref("");

async function submit() {
  if (busy.value) return;
  const username = name.value.trim();
  if (!/^[a-f0-9]{64}$/i.test(code.value.trim()))
    error.value = "请输入完整的 64 位邀请码。";
  else
    error.value =
      registrationNameError(username) ||
      validateNewPassword(password.value, confirm.value);
  if (error.value) return;
  const previous = document.activeElement;
  try {
    const result = await invitationRequest({
      operation: "register",
      code: code.value.trim(),
      username,
      password: password.value,
    });
    if (result.type !== "registered" || !result.data.username)
      throw new Error("未能确认注册结果，请先尝试登录。");
    code.value = password.value = confirm.value = "";
    emit("registered", result.data.username);
  } catch (e) {
    error.value = errorText(e);
    await restoreFormFocus(previous);
  }
}
</script>

<template>
  <form class="stack auth-form" @submit.prevent="submit">
    <div class="field">
      <label for="register-code">邀请码</label>
      <input
        id="register-code"
        v-model="code"
        type="password"
        autocomplete="off"
        placeholder="粘贴完整邀请码"
        required
        :disabled="busy"
      />
    </div>
    <div class="field">
      <label for="register-username">用户名</label>
      <input
        id="register-username"
        v-model="name"
        autocomplete="username"
        maxlength="64"
        required
        :disabled="busy"
      />
    </div>
    <div class="field">
      <label for="register-password">密码</label>
      <input
        id="register-password"
        v-model="password"
        type="password"
        autocomplete="new-password"
        required
        :disabled="busy"
      />
    </div>
    <div class="field">
      <label for="register-confirm">确认密码</label>
      <input
        id="register-confirm"
        v-model="confirm"
        type="password"
        autocomplete="new-password"
        required
        :disabled="busy"
      />
    </div>
    <StatusNotice v-if="error" :text="error" closable @close="error = ''" />
    <button class="button primary large" type="submit" :disabled="busy">
      <LoaderCircle
        v-if="operation === 'invitation_request'"
        :size="16"
        class="spin"
      />
      {{ operation === "invitation_request" ? "正在注册…" : "注册" }}
    </button>
    <button type="button" class="link" :disabled="busy" @click="emit('cancel')">
      <ArrowLeft :size="15" />返回登录
    </button>
  </form>
</template>
