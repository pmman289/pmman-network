<script setup lang="ts">
defineProps<{ collapsed?: boolean }>();
</script>
<template>
  <div class="brand" aria-label="Pmman Network">
    <svg
      aria-hidden="true"
      width="30"
      height="30"
      viewBox="0 0 32 32"
      fill="none"
      stroke="currentColor"
      stroke-linecap="round"
      stroke-linejoin="round"
      stroke-width="3.5"
    >
      <path d="M5 27V10l10-6 11 6v11l-10 6-6-3.5V13l5-3 6 3v5l-5 3" />
    </svg>
    <span v-if="!collapsed">Pmman <b>Network</b></span>
  </div>
</template>
