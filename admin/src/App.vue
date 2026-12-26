<script setup lang="ts">
import zhCn from 'element-plus/es/locale/lang/zh-cn';
import { useAuthStore } from './stores/auth';
import { navigationFailed } from './router';
import LoginView from './views/LoginView.vue';

const auth = useAuthStore();
const reload = () => window.location.reload();
</script>

<template>
  <el-config-provider :locale="zhCn">
    <!-- Logout must also unmount teleported account, invite and enrollment
         dialogs. The fallback cannot depend on fetching a new route chunk. -->
    <LoginView v-if="!auth.authenticated" />
    <main v-else-if="navigationFailed" class="navigation-recovery">
      <el-result
        icon="warning"
        title="页面资源未能加载"
        sub-title="控制台可能已更新，或网络暂时不可用。重新加载后再试。"
      >
        <template #extra>
          <el-button type="primary" @click="reload">重新加载控制台</el-button>
          <el-button @click="auth.logoutRemote()">退出登录</el-button>
        </template>
      </el-result>
    </main>
    <router-view v-else />
  </el-config-provider>
</template>
