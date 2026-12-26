import { computed, onScopeDispose, ref, shallowRef, watch, type Ref, type WatchSource } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import { useAdminStore } from '../stores/admin';
import { useAuthStore } from '../stores/auth';
export { formatDate, formatLastActivity } from '../utils/dates';

export function usePage<T>(initial: T, load: () => Promise<T>) {
  const data = shallowRef<T>(initial);
  const store = useAdminStore();
  onScopeDispose(
    store.attach(async () => {
      const snapshot = await load();
      return () => {
        data.value = snapshot;
      };
    }),
  );
  return { data, store };
}

export function useRead<T>(load: () => Promise<T>) {
  const auth = useAuthStore();
  const data = shallowRef<T>();
  const loading = ref(false);
  const error = ref('');
  let version = 0;
  function reset() {
    version++;
    error.value = '';
    data.value = undefined;
    loading.value = false;
  }
  onScopeDispose(reset);
  async function refresh() {
    const id = ++version;
    const token = auth.session?.token;
    const current = () => id === version && token === auth.session?.token;
    loading.value = true;
    try {
      const next = await load();
      if (current()) {
        data.value = next;
        error.value = '';
      }
    } catch (cause) {
      if (current()) error.value = messageOf(cause, '数据读取失败');
    } finally {
      if (id === version) loading.value = false;
    }
  }
  return { data, loading, error, reset, refresh };
}

export function usePagination<T>(items: Ref<T[]>, filters?: WatchSource | object) {
  const page = ref(1);
  const size = ref(20);
  watch(size, () => {
    page.value = 1;
  });
  if (filters)
    watch(
      filters,
      () => {
        page.value = 1;
      },
      { deep: true },
    );
  watch(
    () => items.value.length,
    (count) => {
      page.value = Math.max(1, Math.min(page.value, Math.ceil(count / size.value)));
    },
  );
  const rows = computed(() =>
    items.value.slice((page.value - 1) * size.value, page.value * size.value),
  );
  return { page, size, rows };
}

export function messageOf(cause: unknown, fallback = '操作失败，请重试') {
  return cause instanceof Error ? cause.message : fallback;
}

export function useMutation() {
  const saving = ref(false);
  const failure = ref('');
  const store = useAdminStore();
  const auth = useAuthStore();
  let alive = true;
  onScopeDispose(() => {
    alive = false;
  });
  async function run<T>(
    task: () => Promise<T>,
    message: string,
    after?: (result: T) => void,
    reload = true,
  ) {
    const token = auth.session?.token;
    if (!token || !alive || saving.value) return;
    saving.value = true;
    failure.value = '';
    try {
      const result = await task();
      if (!alive || auth.session?.token !== token) return;
      after?.(result);
      ElMessage.success(message);
      if (reload) await store.refresh();
    } catch (cause) {
      if (alive && auth.session?.token === token) {
        failure.value = messageOf(cause);
        ElMessage.error(failure.value);
      }
    } finally {
      saving.value = false;
    }
  }
  return { saving, failure, run };
}

export async function confirmAction(message: string, confirmButtonText = '确认') {
  try {
    await ElMessageBox.confirm(message, '操作确认', {
      confirmButtonText,
      cancelButtonText: '取消',
      type: 'warning',
      closeOnClickModal: false,
    });
    return true;
  } catch (reason) {
    if (reason !== 'cancel' && reason !== 'close') ElMessage.error('无法打开确认窗口');
    return false;
  }
}
export const trafficLabel = (mode: string) =>
  ({ internal: '内部网络', split: '境外分流', global: '全局' })[mode] ?? mode;
