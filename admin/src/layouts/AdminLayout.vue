<script setup lang="ts">
import { ref, watch, nextTick } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { Fold, Expand, Refresh, ArrowDown, Lock, SwitchButton } from '@element-plus/icons-vue';
import BrandMark from '../components/BrandMark.vue';
import AdminMenu from '../components/AdminMenu.vue';
import AppearanceSwitch from '../components/AppearanceSwitch.vue';
import { useAuthStore } from '../stores/auth';
import { useAdminStore } from '../stores/admin';
import { formatDate } from '../utils/dates';
const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const store = useAdminStore();
const collapsed = ref(false);
const mobileMenu = ref(false);
const workspace = ref<HTMLElement>();
function toggleMenu() {
  if (window.matchMedia('(max-width: 840px)').matches) mobileMenu.value = true;
  else collapsed.value = !collapsed.value;
}
function handleAccount(command: string) {
  if (command === 'account') return router.push('/account');
  void auth.logoutRemote();
  store.clear();
  return router.replace('/login');
}
watch(
  () => route.path,
  async () => {
    mobileMenu.value = false;
    await nextTick();
    workspace.value?.focus({ preventScroll: true });
  },
);
</script>
<template>
  <el-container class="admin-shell" :class="{ 'is-collapsed': collapsed }">
    <a class="skip-link" href="#main" @click.prevent="workspace?.focus()">跳至主要内容</a>
    <el-aside class="desktop-sidebar" width="var(--nav-width)">
      <BrandMark :collapsed="collapsed" />
      <AdminMenu :collapsed="collapsed" />
    </el-aside>
    <el-container class="workspace" direction="vertical">
      <el-header class="admin-header">
        <div class="header-left">
          <el-button
            text
            :icon="collapsed ? Expand : Fold"
            aria-label="展开或收起导航"
            title="展开或收起导航"
            @click="toggleMenu"
          />
          <el-breadcrumb separator="/">
            <el-breadcrumb-item>{{ route.meta.section }}</el-breadcrumb-item>
            <el-breadcrumb-item>{{ route.meta.title }}</el-breadcrumb-item>
          </el-breadcrumb>
        </div>
        <div class="header-right">
          <template v-if="store.connected">
            <span class="last-update" :title="formatDate(store.updatedAt)">
              <template v-if="store.updatedAt"
                ><span class="time-prefix">更新于 </span
                >{{
                  new Date(store.updatedAt).toLocaleTimeString('zh-CN', { hour12: false })
                }}</template
              >
              <template v-else>{{ store.loading ? '读取中' : '尚未更新' }}</template>
            </span>
            <el-button
              text
              :icon="Refresh"
              :loading="store.loading"
              aria-label="刷新当前页面"
              :title="'刷新当前页面 · ' + formatDate(store.updatedAt)"
              @click="store.refresh()"
              ><span class="refresh-label">刷新</span></el-button
            >
          </template>
          <AppearanceSwitch />
          <el-dropdown trigger="click" @command="handleAccount">
            <el-button
              text
              class="identity"
              :aria-label="`管理员 ${auth.session?.username}，账户菜单`"
            >
              <el-avatar :size="28">{{
                auth.session?.username.slice(0, 1).toUpperCase()
              }}</el-avatar>
              <span class="identity-name">{{ auth.session?.username }}</span>
              <el-icon><ArrowDown /></el-icon>
            </el-button>
            <template #dropdown>
              <el-dropdown-menu>
                <el-dropdown-item command="account" :icon="Lock">账号安全</el-dropdown-item>
                <el-dropdown-item command="logout" :icon="SwitchButton">退出登录</el-dropdown-item>
              </el-dropdown-menu>
            </template>
          </el-dropdown>
        </div>
      </el-header>
      <el-main class="admin-main">
        <div id="main" ref="workspace" class="main-content" tabindex="-1">
          <el-alert
            v-if="store.error"
            :title="store.error"
            :description="
              store.updatedAt
                ? '显示上次成功读取的数据，内容可能已过期。请刷新重试。'
                : '无法载入本页数据，请刷新重试。'
            "
            type="error"
            show-icon
            :closable="false"
            role="alert"
          />
          <router-view :key="route.path" />
        </div>
      </el-main>
    </el-container>
    <el-drawer
      v-model="mobileMenu"
      direction="ltr"
      size="252px"
      title="Pmman Network"
      class="navigation-drawer"
      destroy-on-close
    >
      <AdminMenu @navigate="mobileMenu = false" />
    </el-drawer>
  </el-container>
</template>
