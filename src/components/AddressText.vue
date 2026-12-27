<script setup lang="ts">
defineProps<{ address: string }>();
</script>

<template>
  <span class="mono"
    ><template v-for="(group, i) in address.split(/(?<=:)(?!:)/)" :key="i"
      ><wbr v-if="i" />{{ group }}</template
    ></span
  >
</template>
