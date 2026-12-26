<script setup lang="ts">
import { useRoute } from 'vue-router';
import { sections } from '../router';
import { useAuthStore } from '../stores/auth';
defineProps<{ collapsed?: boolean }>();
const emit = defineEmits<{ navigate: [] }>();
const route = useRoute();
const auth = useAuthStore();
</script>
<template>
  <nav class="admin-nav" :class="{ compact: collapsed }" aria-label="管理导航">
    <div v-for="group in sections" :key="group.section">
      <div class="nav-title" aria-hidden="true">{{ group.section }}</div>
      <el-menu
        :aria-label="group.section"
        :default-active="group.pages.some((p) => '/' + p.path === route.path) ? route.path : ''"
        :collapse="collapsed"
        :collapse-transition="false"
        router
        @select="emit('navigate')"
      >
        <el-menu-item
          v-for="page in group.pages"
          :key="page.path"
          :index="'/' + page.path"
          :aria-label="page.title"
          :aria-current="route.path === '/' + page.path ? 'page' : undefined"
          :disabled="auth.session?.must_change_password && page.path !== 'account'"
        >
          <el-icon><component :is="page.icon" /></el-icon
          ><template #title>{{ page.title }}</template>
        </el-menu-item>
      </el-menu>
    </div>
  </nav>
</template>
