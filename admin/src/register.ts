import { createApp } from 'vue';
import './composables/useTheme';
import './styles/base.css';
import RegisterView from './views/RegisterView.vue';
createApp(RegisterView).mount('#app');
