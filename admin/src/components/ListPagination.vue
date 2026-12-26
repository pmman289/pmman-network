<script setup lang="ts">
import { onScopeDispose, ref } from 'vue';
defineProps<{ total: number; sizes?: number[] }>();
const page = defineModel<number>('page', { required: true });
const size = defineModel<number>('size', { required: true });
const narrow = window.matchMedia('(max-width: 660px)');
const compact = ref(narrow.matches);
const update = () => (compact.value = narrow.matches);
narrow.addEventListener('change', update);
onScopeDispose(() => narrow.removeEventListener('change', update));
</script>
<template>
  <div class="pagination">
    <span>共 {{ total.toLocaleString('zh-CN') }} 条</span>
    <el-pagination
      v-model:current-page="page"
      v-model:page-size="size"
      :page-sizes="sizes ?? [10, 20, 50]"
      :total="total"
      :pager-count="5"
      :size="compact ? 'small' : 'default'"
      :layout="compact ? 'sizes, prev, slot, next' : 'sizes, prev, pager, next'"
    >
      <span v-if="compact" class="mobile-page"
        >{{ page }} / {{ Math.max(1, Math.ceil(total / size)) }}</span
      >
    </el-pagination>
  </div>
</template>
