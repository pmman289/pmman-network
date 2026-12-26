import { createApp } from 'vue';
import { createPinia } from 'pinia';
import { ElMessageBox, ElMessage } from 'element-plus';
import './composables/useTheme';
import './styles/base.css';
import './styles/theme.css';
import App from './App.vue';
import { router } from './router';
import { useAuthStore } from './stores/auth';
import { useAdminStore } from './stores/admin';

const app = createApp(App);
app.use(createPinia());
app.use(router);
window.addEventListener('pmman:unauthorized', () => {
  const auth = useAuthStore();
  if (!auth.session) return;
  auth.logout('登录已失效，请重新登录');
  useAdminStore().clear();
  ElMessageBox.close();
  ElMessage.closeAll();
  void router.replace('/login');
});
app.mount('#app');
