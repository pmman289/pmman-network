import { computed, ref } from 'vue';
import { defineStore } from 'pinia';
import { api } from '../api/admin';
import { readSession, saveSession, validSession } from '../auth/session';

export const useAuthStore = defineStore('auth', () => {
  const session = ref(readSession());
  const notice = ref('');
  const authenticated = computed(() => !!session.value);
  let generation = 0;
  let timer: number | undefined;
  function scheduleExpiry() {
    window.clearTimeout(timer);
    if (!session.value) return;
    const delay = Date.parse(session.value.expires_at) - Date.now();
    timer = window.setTimeout(
      () => {
        if (!validSession(session.value)) window.dispatchEvent(new Event('pmman:unauthorized'));
        else scheduleExpiry();
      },
      Math.max(1, Math.min(delay, 2_147_483_647)),
    );
  }
  scheduleExpiry();
  async function login(username: string, password: string) {
    const version = ++generation;
    const result = await api.login(username, password);
    try {
      if (generation !== version) throw new Error('登录状态已变更');
      if (result?.role === 'user') throw new Error('此账户没有管理后台访问权限');
      if (!validSession(result)) throw new Error('登录响应无效或会话已到期');
      saveSession(result);
      session.value = result;
      notice.value = '';
      scheduleExpiry();
    } catch (error) {
      // A regular user's successful authentication also issues a server session.
      if (result?.token)
        await api.logout(result.token).catch(() => {
          notice.value = '请在客户端检查登录状态';
        });
      throw error;
    }
  }
  function logout(message = '') {
    generation++;
    window.clearTimeout(timer);
    session.value = null;
    saveSession(null);
    notice.value = message;
  }
  async function logoutRemote() {
    const token = session.value?.token;
    logout();
    const version = generation;
    if (!token) return;
    try {
      await api.logout(token);
    } catch {
      if (generation === version) notice.value = '本机已退出，无法确认主控已注销会话';
    }
  }
  return { session, notice, authenticated, login, logout, logoutRemote };
});
