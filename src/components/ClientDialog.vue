<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from "vue";
import { X } from "@lucide/vue";
import { useClient } from "../composables/useClient";

const props = defineProps<{
  title: string;
  closeLabel: string;
  pending?: boolean;
  wide?: boolean;
  dismiss?: () => void;
}>();
const { panel } = useClient();
const dialog = ref<HTMLDialogElement>();
const heading = ref<HTMLHeadingElement>();
const id = useId();
function close() {
  if (props.pending) return;
  if (props.dismiss) props.dismiss();
  else panel.value = null;
}
onMounted(() => dialog.value?.showModal());
onBeforeUnmount(() => dialog.value?.close());
watch(
  () => props.title,
  async () => {
    await nextTick();
    heading.value?.focus();
  },
);
</script>
<template>
  <dialog
    ref="dialog"
    :class="{ wide }"
    :aria-labelledby="id"
    @cancel.prevent="close"
  >
    <div class="modal-layout">
      <div class="modal-header">
        <h2 :id="id" ref="heading" tabindex="-1">{{ title }}</h2>
        <button
          class="icon-button"
          :disabled="pending"
          :aria-label="closeLabel"
          @click="close"
        >
          <X :size="19" />
        </button>
      </div>
      <div class="modal-body"><slot /></div>
      <div v-if="$slots.footer" class="modal-footer">
        <slot name="footer" />
      </div>
    </div>
  </dialog>
</template>
