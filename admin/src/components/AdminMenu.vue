<script setup lang="ts">
import { useRoute } from 'vue-router';
import { sections } from '../router';
import { useAuthStore } from '../stores/auth';
defineProps<{ collapsed?: boolean }>();
const emit = defineEmits<{ navigate: [] }>();
const route = useRoute();
const auth = useAuthStore();
const disabled = (path: string) => !!auth.session?.must_change_password && path !== 'account';

// Element Plus only binds keyboard navigation to horizontal menus. Share
// its click path so permissions, router navigation and drawer closing agree.
function navigateByKey(event: KeyboardEvent) {
  if (!(event.target instanceof HTMLElement) || !(event.currentTarget instanceof HTMLElement))
    return;
  const items = Array.from(
    event.currentTarget.querySelectorAll<HTMLElement>('[role=menuitem][tabindex="0"]'),
  );
  const index = items.indexOf(event.target);
  if (index === -1 || event.altKey || event.ctrlKey || event.metaKey) return;
  if (event.key === 'Enter' || event.key === ' ') {
    event.preventDefault();
    if (!event.repeat) event.target.click();
    return;
  }
  const next: Record<string, number> = {
    ArrowDown: (index + 1) % items.length,
    ArrowUp: (index + items.length - 1) % items.length,
    Home: 0,
    End: items.length - 1,
  };
  if (Object.hasOwn(next, event.key)) {
    event.preventDefault();
    items[next[event.key]].focus();
  }
}
</script>
<template>
  <nav
    class="admin-nav"
    :class="{ compact: collapsed }"
    aria-label="管理导航"
    @keydown="navigateByKey"
  >
    <div v-for="group in sections" :key="group.section">
      <div class="nav-title" aria-hidden="true">{{ group.section }}</div>
      <el-menu
        :aria-label="group.section"
        aria-orientation="vertical"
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
          :disabled="disabled(page.path)"
          :tabindex="disabled(page.path) ? -1 : 0"
          :aria-disabled="disabled(page.path)"
        >
          <el-icon><component :is="page.icon" /></el-icon
          ><template #title>{{ page.title }}</template>
        </el-menu-item>
      </el-menu>
    </div>
  </nav>
</template>
