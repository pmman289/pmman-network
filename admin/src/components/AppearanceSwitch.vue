<script setup lang="ts">
import { Monitor, Moon, Sunny } from '@element-plus/icons-vue';
import { ElMessage } from 'element-plus';
import { theme, setTheme, type Theme } from '../composables/useTheme';
const options = {
  auto: { label: '跟随系统', icon: Monitor },
  light: { label: '浅色', icon: Sunny },
  dark: { label: '深色', icon: Moon },
};
function change(value: Theme) {
  if (!setTheme(value)) ElMessage.warning('浏览器不允许保存外观偏好，本次已生效');
}
</script>
<template>
  <el-dropdown trigger="click" @command="change">
    <el-button
      text
      :icon="options[theme].icon"
      :aria-label="`外观设置，当前${options[theme].label}`"
      title="外观设置"
    />
    <template #dropdown>
      <el-dropdown-menu>
        <el-dropdown-item
          v-for="(item, key) in options"
          :key="key"
          :icon="item.icon"
          :command="key"
          :class="{ 'is-current': theme === key }"
          >{{ item.label }}{{ theme === key ? ' ✓' : '' }}</el-dropdown-item
        >
      </el-dropdown-menu>
    </template>
  </el-dropdown>
</template>
