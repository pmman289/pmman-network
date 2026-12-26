import { ref } from 'vue';
import { defineStore } from 'pinia';
import { useAuthStore } from './auth';

type Load = () => Promise<() => void>;

// Each mounted page owns its snapshot. The shell owns refresh and stale/error
// feedback, never payloads or form drafts. A changed route detaches its loader.
export const useAdminStore = defineStore('admin', () => {
  const loading = ref(false);
  const error = ref('');
  const updatedAt = ref('');
  const connected = ref(false);
  let current: Load | undefined;
  let revision = 0;

  function clear() {
    revision++;
    current = undefined;
    connected.value = loading.value = false;
    error.value = updatedAt.value = '';
  }
  function attach(load: Load) {
    clear();
    current = load;
    connected.value = true;
    void refresh();
    return () => {
      if (current === load) clear();
    };
  }
  async function refresh() {
    const auth = useAuthStore();
    const token = auth.session?.token;
    if (!token || auth.session?.must_change_password || !current) return;
    const version = ++revision;
    const valid = () => version === revision && token === auth.session?.token;
    loading.value = true;
    try {
      const publish = await current();
      if (!valid()) return;
      publish();
      updatedAt.value = new Date().toISOString();
      error.value = '';
    } catch (cause) {
      if (valid()) error.value = cause instanceof Error ? cause.message : '数据读取失败';
    } finally {
      if (version === revision) loading.value = false;
    }
  }
  return { connected, loading, error, updatedAt, refresh, clear, attach };
});
