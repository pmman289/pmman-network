<script setup lang="ts">
import { reactive, ref } from 'vue';
import { useRouter } from 'vue-router';
import { User, Lock, Right } from '@element-plus/icons-vue';
import type { FormInstance, FormRules } from 'element-plus';
import { useAuthStore } from '../stores/auth';
import AuthLayout from '../layouts/AuthLayout.vue';
import { restoreFormFocus } from '../../../shared/ui/formFocus';
const auth = useAuthStore();
const router = useRouter();
const form = reactive({ username: '', password: '' });
const formRef = ref<FormInstance>();
const loading = ref(false);
const error = ref('');
const rules: FormRules = {
  username: [{ required: true, whitespace: true, message: '请输入用户名', trigger: 'blur' }],
  password: [{ required: true, message: '请输入密码', trigger: 'blur' }],
};
async function submit() {
  if (loading.value) return;
  const previous = document.activeElement;
  loading.value = true;
  error.value = '';
  try {
    if (!(await formRef.value?.validate().catch(() => false))) return;
    await auth.login(form.username.trim(), form.password);
    form.password = '';
    await router.replace(auth.session?.must_change_password ? '/account' : '/overview');
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : '登录失败';
  } finally {
    loading.value = false;
    await restoreFormFocus(previous);
  }
}
</script>
<template>
  <AuthLayout title="管理员登录" description="使用管理员账户进入网络控制台。">
    <el-alert
      v-if="error || auth.notice"
      :title="error || auth.notice"
      type="error"
      show-icon
      :closable="false"
      role="alert"
    />
    <el-form
      ref="formRef"
      :model="form"
      :rules="rules"
      label-position="top"
      size="large"
      :disabled="loading"
      @submit.prevent="submit"
    >
      <el-form-item label="用户名" prop="username"
        ><el-input
          v-model="form.username"
          :prefix-icon="User"
          placeholder="管理员用户名"
          autocomplete="username"
          autocapitalize="none"
      /></el-form-item>
      <el-form-item label="密码" prop="password"
        ><el-input
          v-model="form.password"
          :prefix-icon="Lock"
          type="password"
          show-password
          placeholder="请输入密码"
          autocomplete="current-password"
      /></el-form-item>
      <el-button type="primary" native-type="submit" :loading="loading">
        {{ loading ? '正在登录…' : '登录控制台' }}
        <el-icon v-if="!loading" class="el-icon--right" aria-hidden="true"><Right /></el-icon>
      </el-button>
    </el-form>
  </AuthLayout>
</template>
