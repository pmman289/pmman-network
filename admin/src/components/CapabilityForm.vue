<script setup lang="ts">
import { capabilityOptions, type Capabilities } from '../types';
defineProps<{ disabled?: boolean }>();
const model = defineModel<Capabilities>({ required: true });
</script>
<template>
  <div class="capability-grid">
    <el-checkbox
      v-for="option in capabilityOptions"
      :key="option.key"
      v-model="model[option.key]"
      :disabled="disabled"
      >{{ option.label }}</el-checkbox
    >
  </div>
</template>
