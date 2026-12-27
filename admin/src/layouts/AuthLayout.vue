<script setup lang="ts">
import AppearanceSwitch from '../components/AppearanceSwitch.vue';
import BrandMark from '../../../shared/ui/BrandMark.vue';
import NetworkScene from '../../../shared/ui/NetworkScene.vue';
defineProps<{ title: string; description: string }>();
</script>
<template>
  <el-container class="auth-page">
    <NetworkScene />
    <el-container class="auth-content" direction="vertical">
      <el-header>
        <BrandMark class="compact-brand" />
        <AppearanceSwitch />
      </el-header>
      <el-main>
        <div class="auth-form">
          <div class="auth-heading">
            <h1>{{ title }}</h1>
            <p>{{ description }}</p>
          </div>
          <slot />
        </div>
      </el-main>
    </el-container>
  </el-container>
</template>
<style scoped>
.auth-page {
  --auth-space: clamp(22px, 4vw, 60px);
  min-height: 100vh;
  min-height: 100dvh;
  background: var(--surface);
}
.auth-page .pn-scene {
  position: sticky;
  top: 0;
  height: 100vh;
  height: 100dvh;
}
.auth-content {
  min-width: 0;
}
.el-header {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  height: 96px;
  padding: 0 var(--auth-space);
}
.el-header .compact-brand {
  display: none;
}
.el-header :deep(.el-dropdown .el-button) {
  font-size: 18px;
  border-radius: 50%;
  padding: 0;
  height: 40px;
  width: 40px;
}
.el-main {
  display: flex;
  padding: 12px var(--auth-space) 100px;
  overflow: visible;
}
.auth-form {
  width: min(100%, 382px);
  margin: auto;
  animation: pn-arrive 0.46s var(--pn-out);
}
.auth-heading {
  margin-bottom: 30px;
}
.auth-heading h1 {
  font-size: 30px;
}
.auth-heading p {
  margin-top: 9px;
  color: var(--muted);
  font-size: 14px;
  line-height: 1.6;
}
.auth-form :deep(.el-button[type='submit']) {
  width: 100%;
  height: 46px;
  margin-top: 5px;
  font-size: 15px;
}
.auth-form :deep(.el-form-item) {
  margin-bottom: 20px;
}
.auth-form :deep(.el-form-item .el-form-item__label) {
  line-height: 1.55;
  height: auto;
  margin-bottom: 8px;
}
.auth-form :deep(.el-input__wrapper) {
  min-height: 46px;
  padding-inline: 14px;
}
.auth-form :deep(.el-input__prefix) {
  color: var(--pn-quiet);
  font-size: 17px;
}
@media (max-height: 720px) {
  .el-main {
    padding-block: 8px 36px;
  }
  .el-header {
    height: 72px;
  }
  .auth-heading {
    margin-bottom: 20px;
  }
  .auth-form :deep(.el-form-item) {
    margin-bottom: 16px;
  }
}
@media (max-width: 700px) {
  .el-header .compact-brand {
    display: inline-flex;
    margin-right: auto;
  }
  .el-header {
    height: 84px;
  }
  .el-main {
    padding-bottom: 66px;
  }
  .auth-heading h1 {
    font-size: 26px;
  }
}
</style>
