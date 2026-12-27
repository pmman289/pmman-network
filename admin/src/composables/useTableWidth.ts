import { computed, ref, useTemplateRef, watch } from 'vue';

// Measure the table itself so a sidebar toggle can restore columns without a window resize.
export function useTableWidth(fullWidth: number, narrowWidth = 520, refName = 'table') {
  const table = useTemplateRef<{ $el: HTMLElement }>(refName);
  const width = ref(0);
  const compact = computed(() => width.value < fullWidth);
  const narrow = computed(() => width.value < narrowWidth);

  watch(table, (instance, _, onCleanup) => {
    if (!instance) return;
    width.value = instance.$el.clientWidth;
    const observer = new ResizeObserver(([entry]) => {
      width.value = entry.contentRect.width;
    });
    observer.observe(instance.$el);
    onCleanup(() => observer.disconnect());
  });

  return { width, compact, narrow };
}
