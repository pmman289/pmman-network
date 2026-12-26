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
  <el-menu
    class="admin-nav"
    aria-label="管理导航"
    :default-active="route.path"
    :collapse="collapsed"
    :collapse-transition="false"
    router
    @select="emit('navigate')"
  >
    <el-menu-item-group v-for="group in sections" :key="group.section" :title="group.section">
      <el-menu-item
        v-for="page in group.pages"
        :key="page.path"
        :index="'/' + page.path"
        :aria-label="page.title"
        :aria-current="route.path === '/' + page.path ? 'page' : undefined"
        :disabled="auth.session?.must_change_password && page.path !== 'account'"
      >
        <el-icon><component :is="page.icon" /></el-icon><template #title>{{ page.title }}</template>
      </el-menu-item>
    </el-menu-item-group>
  </el-menu>
</template>
