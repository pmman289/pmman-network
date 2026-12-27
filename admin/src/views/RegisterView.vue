<script setup lang="ts">
import { reactive, ref } from 'vue';
import type { FormInstance, FormRules } from 'element-plus';
import zhCn from 'element-plus/es/locale/lang/zh-cn';
import { registerAccount } from '../api/registration';
import AuthLayout from '../layouts/AuthLayout.vue';
import { restoreFormFocus } from '../../../shared/ui/formFocus';
import { usernameRules, passwordRules, repeatPassword } from '../composables/credentials';

const form = reactive({
  code: new URLSearchParams(window.location.hash.slice(1)).get('invite') ?? '',
  username: '',
  password: '',
  confirm: '',
});
window.history.replaceState(null, '', window.location.pathname);
const formRef = ref<FormInstance>();
const pending = ref(false);
const error = ref('');
const done = ref(false);
const rules: FormRules = {
  code: [
    { required: true, message: '请输入邀请码', trigger: 'blur' },
    { pattern: /^[a-fA-F0-9]{64}$/, message: '邀请码应包含 64 位十六进制字符', trigger: 'blur' },
  ],
  username: usernameRules,
  password: passwordRules,
  confirm: repeatPassword(() => form.password),
};
async function submit() {
  if (pending.value || done.value) return;
  const previous = document.activeElement;
  pending.value = true;
  error.value = '';
  try {
    if (!(await formRef.value?.validate().catch(() => false))) return;
    await registerAccount({ code: form.code, username: form.username, password: form.password });
    done.value = true;
    form.code = form.password = form.confirm = '';
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : '注册结果未确认，请先在客户端尝试登录';
  } finally {
    pending.value = false;
    await restoreFormFocus(previous);
  }
}
</script>
<template>
  <el-config-provider :locale="zhCn">
    <AuthLayout title="使用邀请码注册" description="注册后，请在 Pmman Network 客户端登录。">
      <el-result
        v-if="done"
        icon="success"
        title="注册成功"
        :sub-title="`登录用户名为 ${form.username}`"
        role="status"
      />
      <el-form
        v-else
        ref="formRef"
        :model="form"
        :rules="rules"
        label-position="top"
        :disabled="pending"
        @submit.prevent="submit"
      >
        <el-form-item label="邀请码" prop="code"
          ><el-input
            v-model.trim="form.code"
            autocomplete="off"
            type="password"
            show-password
            placeholder="输入完整邀请码"
        /></el-form-item>
        <el-form-item label="用户名" prop="username"
          ><el-input
            v-model.trim="form.username"
            autocomplete="username"
            autocapitalize="none"
            maxlength="64"
            placeholder="字母、数字、点、短横线或下划线"
        /></el-form-item>
        <el-form-item label="密码" prop="password"
          ><el-input
            v-model="form.password"
            type="password"
            show-password
            autocomplete="new-password"
            maxlength="256"
        /></el-form-item>
        <el-form-item label="确认密码" prop="confirm"
          ><el-input
            v-model="form.confirm"
            type="password"
            show-password
            autocomplete="new-password"
            maxlength="256"
        /></el-form-item>
        <el-alert v-if="error" :title="error" type="error" :closable="false" role="alert" />
        <el-button native-type="submit" type="primary" size="large" :loading="pending">{{
          pending ? '正在注册…' : '注册'
        }}</el-button>
      </el-form>
    </AuthLayout>
  </el-config-provider>
</template>
