<script setup lang="ts">
import AppearanceSwitch from '../components/AppearanceSwitch.vue';
import BrandMark from '../components/BrandMark.vue';
defineProps<{ title: string; description: string }>();
</script>
<template>
  <main class="auth-page">
    <header><BrandMark /><AppearanceSwitch /></header>
    <div class="auth-center">
      <el-card shadow="never">
        <div class="auth-heading">
          <h1>{{ title }}</h1>
          <p>{{ description }}</p>
        </div>
        <slot />
      </el-card>
    </div>
  </main>
</template>
<style scoped>
.auth-page {
  min-height: 100vh;
  min-height: 100dvh;
  display: grid;
  grid-template-rows: auto 1fr;
}
header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 20px clamp(16px, 4vw, 64px);
}
.auth-center {
  display: grid;
  place-items: center;
  padding: 24px 16px 10vh;
}
.auth-center .el-card {
  width: min(100%, 432px);
  --el-card-padding: clamp(22px, 5vw, 36px);
  border-top: 3px solid var(--el-color-primary);
  box-shadow: 0 12px 36px -18px #0a283522;
}
.auth-heading {
  margin-bottom: 26px;
}
.auth-heading p {
  margin-top: 8px;
  color: var(--muted);
  font-size: 14px;
  line-height: 1.6;
}
.auth-center :deep(.el-button[type='submit']) {
  width: 100%;
  margin-top: 8px;
}
.auth-center :deep(.el-form-item) {
  margin-bottom: 23px;
}
@media (max-height: 720px) {
  .auth-center {
    padding-block: 0 24px;
  }
}
</style>
