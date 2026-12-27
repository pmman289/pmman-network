<script setup lang="ts">
import type { Component } from 'vue';
defineProps<{ name: string; icon?: Component }>();
</script>

<template>
  <div class="row-identity">
    <el-avatar :size="32" :shape="icon ? 'square' : 'circle'" :icon="icon" aria-hidden="true">
      {{ name.slice(0, 1).toUpperCase() }}
    </el-avatar>
    <div class="identity-text">
      <strong>{{ name }}</strong>
      <div class="identity-meta"><slot /></div>
    </div>
  </div>
</template>

<style scoped>
.row-identity {
  container-type: inline-size;
  display: flex;
  align-items: center;
  gap: 10px;
  overflow-wrap: anywhere;
}
.el-avatar {
  flex: none;
  background: var(--el-color-primary-light-9);
  color: var(--el-color-primary);
  font-size: 13px;
  font-weight: 600;
}
.el-avatar--icon {
  font-size: 17px;
}
.identity-text {
  min-width: 0;
  line-height: 1.45;
}
strong {
  font-size: 14px;
  font-weight: 600;
}
.identity-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 3px 7px;
  margin-top: 3px;
  color: var(--muted);
  font-size: 12px;
}
@container (max-width: 143px) {
  .el-avatar {
    display: none;
  }
}
</style>
