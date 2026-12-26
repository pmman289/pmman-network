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
function resize(value: number) {
  size.value = value;
  page.value = 1;
}
</script>
<template>
  <div class="pagination">
    <span>共 {{ total.toLocaleString('zh-CN') }} 条</span>
    <div class="pagination-controls">
      <el-select
        class="page-size"
        :model-value="size"
        aria-label="每页显示条数"
        :size="compact ? 'small' : 'default'"
        @change="resize"
      >
        <el-option
          v-for="count in sizes ?? [10, 20, 50]"
          :key="count"
          :value="count"
          :label="String(count) + ' 条/页'"
        />
      </el-select>
      <el-pagination
        v-model:current-page="page"
        :page-size="size"
        :total="total"
        :pager-count="5"
        :size="compact ? 'small' : 'default'"
        :layout="compact ? 'prev, slot, next' : 'prev, pager, next'"
      >
        <span v-if="compact" class="mobile-page"
          >{{ page }} / {{ Math.max(1, Math.ceil(total / size)) }}</span
        >
      </el-pagination>
    </div>
  </div>
</template>
<style scoped>
.pagination-controls {
  display: flex;
  gap: 10px;
  align-items: center;
  flex-wrap: wrap;
  justify-content: flex-end;
  max-width: 100%;
}
.page-size {
  width: 110px;
}
@media (max-width: 660px) {
  .page-size {
    width: 90px;
  }
  .pagination-controls {
    gap: 6px;
  }
}
</style>
