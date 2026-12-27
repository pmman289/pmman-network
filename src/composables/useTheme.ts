import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import type { ThemePreference } from "../types/client";
import { switchPalette } from "../../shared/ui/switchPalette";

const STORAGE_KEY = "pmman.appearance";

export function useTheme() {
  const preference = ref<ThemePreference>("system");
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const systemReduced = ref(motion.matches);
  const reduceMotion = ref(false);
  const systemDark = ref(media.matches);
  try {
    // Keep the original plain-text preference until a motion override is set.
    const raw = localStorage.getItem(STORAGE_KEY);
    const saved = raw?.startsWith("{") ? JSON.parse(raw) : raw;
    const theme = typeof saved === "string" ? saved : saved?.theme;
    if (theme === "system" || theme === "light" || theme === "dark")
      preference.value = theme;
    reduceMotion.value = saved?.reduceMotion === true;
  } catch {
    /* A storage restriction must not prevent opening the client. */
  }
  const dark = computed(
    () =>
      preference.value === "dark" ||
      (preference.value === "system" && systemDark.value),
  );
  watch(
    dark,
    (value) => {
      document.documentElement.dataset.theme = value ? "dark" : "light";
    },
    { immediate: true },
  );
  watch(
    reduceMotion,
    (value) => {
      document.documentElement.toggleAttribute("data-reduce-motion", value);
    },
    { immediate: true },
  );
  watch([preference, reduceMotion], ([theme, reduced]) => {
    try {
      localStorage.setItem(
        STORAGE_KEY,
        reduced ? JSON.stringify({ theme, reduceMotion: true }) : theme,
      );
    } catch {
      /* Keep the session preference. */
    }
  });
  function changed(event: MediaQueryListEvent) {
    systemDark.value = event.matches;
  }
  function motionChanged(event: MediaQueryListEvent) {
    systemReduced.value = event.matches;
  }
  onMounted(() => {
    media.addEventListener("change", changed);
    motion.addEventListener("change", motionChanged);
  });
  onUnmounted(() => {
    media.removeEventListener("change", changed);
    motion.removeEventListener("change", motionChanged);
  });
  function chooseTheme(value: ThemePreference, event: MouseEvent) {
    const nextDark =
      value === "dark" || (value === "system" && systemDark.value);
    const trigger = event.currentTarget;
    switchPalette(
      nextDark !== dark.value && trigger instanceof Element ? trigger : null,
      () => {
        preference.value = value;
      },
    );
  }
  return { preference, dark, reduceMotion, systemReduced, chooseTheme };
}
