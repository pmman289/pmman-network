import {
  inject,
  onMounted,
  onUnmounted,
  provide,
  ref,
  watch,
  type InjectionKey,
} from "vue";
import { desktopBridge } from "../ipc/bridge";
import { createClientState } from "./clientState";
import type { ClientPage } from "../types/client";
import { useTheme } from "./useTheme";

type Panel = "details" | "update" | "account" | "invitations" | "password";
const key: InjectionKey<ReturnType<typeof provideClient>> =
  Symbol("Pmman client");

export function provideClient() {
  const state = createClientState(desktopBridge);
  const theme = useTheme();
  const page = ref<ClientPage>("connection");
  const panel = ref<Panel | null>(null);
  const settingsSection = ref<"network" | "appearance" | "about">("network");
  let timer: number | undefined;
  let prompted = "";
  const runTick = () =>
    void state.tick(
      page.value === "forwards",
      !document.hidden,
      panel.value !== null,
    );
  const resync = () => {
    if (!document.hidden) void state.refresh();
  };

  watch(
    () =>
      state.status.value.authenticated
        ? (state.status.value.userId ?? state.status.value.username ?? true)
        : false,
    () => {
      page.value = "connection";
      settingsSection.value = "network";
      if (panel.value !== "update") panel.value = null;
    },
  );
  watch(
    [
      () => state.status.value.clientUpdate,
      panel,
      state.starting,
      state.unavailable,
    ],
    ([update, open, starting, offline]) => {
      if (open === "update" && update.availableVersion)
        prompted = update.availableVersion;
      if (open || starting || offline) return;
      const version = update.availableVersion;
      if (
        version &&
        prompted !== version &&
        (update.state === "available" || update.state === "ready")
      ) {
        prompted = version;
        panel.value = "update";
      }
    },
    { flush: "post" },
  );
  watch(page, (value) => {
    if (value === "forwards") void state.refreshForwards();
  });

  onMounted(() => {
    runTick();
    timer = window.setInterval(runTick, 1000);
    document.addEventListener("visibilitychange", resync);
  });
  onUnmounted(() => {
    state.dispose();
    window.clearInterval(timer);
    document.removeEventListener("visibilitychange", resync);
  });

  const client = { ...state, ...theme, page, panel, settingsSection };
  provide(key, client);
  return client;
}
export function useClient() {
  const client = inject(key);
  if (!client) throw new Error("客户端未初始化。");
  return client;
}
