<script setup lang="ts">
import { computed } from "vue";
import { CircleCheck, CircleAlert, TriangleAlert, X } from "@lucide/vue";
import { messageSummary, redact } from "../utils/presentation";
const props = withDefaults(
  defineProps<{
    text: string;
    kind?: "error" | "info" | "warning";
    summaryText?: string;
    closable?: boolean;
  }>(),
  { kind: "error", closable: false, summaryText: undefined },
);
defineEmits<{ close: [] }>();
const detail = computed(() => redact(props.text));
const summary = computed(
  () =>
    props.summaryText ??
    messageSummary(
      detail.value,
      props.kind === "error"
        ? "操作失败，请重试。"
        : props.kind === "warning"
          ? "请查看服务提示。"
          : "操作已完成。",
    ),
);
</script>

<template>
  <div
    :class="['inline-notice', kind]"
    :role="kind === 'error' ? 'alert' : 'status'"
  >
    <TriangleAlert v-if="kind === 'warning'" :size="18" />
    <CircleAlert v-else-if="kind === 'error'" :size="18" />
    <CircleCheck v-else :size="18" />
    <div class="notice-content">
      <p>{{ summary }}</p>
      <details v-if="summary !== detail" class="diagnostic-disclosure">
        <summary>查看详情</summary>
        <pre>{{ detail }}</pre>
      </details>
    </div>
    <button
      v-if="closable"
      type="button"
      class="icon-button"
      aria-label="关闭提示"
      @click="$emit('close')"
    >
      <X :size="16" />
    </button>
  </div>
</template>
