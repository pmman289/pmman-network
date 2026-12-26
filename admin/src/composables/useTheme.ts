import { ref } from 'vue';

export type Theme = 'auto' | 'light' | 'dark';
const key = 'pmman-admin-appearance';
const preference = window.matchMedia('(prefers-color-scheme: dark)');
function restore(): Theme {
  try {
    const saved = localStorage.getItem(key);
    if (saved === 'light' || saved === 'dark') return saved;
  } catch {
    return 'auto';
  }
  return 'auto';
}
export const theme = ref<Theme>(restore());
function apply() {
  const dark = theme.value === 'dark' || (theme.value === 'auto' && preference.matches);
  document.documentElement.classList.toggle('dark', dark);
}
export function setTheme(value: Theme) {
  theme.value = value;
  apply();
  try {
    localStorage.setItem(key, value);
  } catch {
    return false;
  }
  return true;
}
apply();
preference.addEventListener('change', apply);
