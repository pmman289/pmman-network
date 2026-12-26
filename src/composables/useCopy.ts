import { onUnmounted, ref } from "vue";

export function useCopy() {
  const feedback = ref("");
  let sequence = 0;
  let timer: number | undefined;
  async function copy(text: string, label: string) {
    const current = ++sequence;
    window.clearTimeout(timer);
    try {
      await navigator.clipboard.writeText(text);
      if (current === sequence) feedback.value = `${label}已复制。`;
    } catch {
      if (current === sequence)
        feedback.value = "无法访问剪贴板，请选中文字后按 Ctrl+C 复制。";
    }
    if (current === sequence)
      timer = window.setTimeout(() => {
        feedback.value = "";
      }, 4500);
  }
  onUnmounted(() => {
    sequence++;
    window.clearTimeout(timer);
  });
  return { copy, feedback };
}
