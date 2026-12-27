<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import {
  ArrowDownToLine,
  Activity,
  ChevronsUpDown,
  ArrowRightLeft,
  LoaderCircle,
  Shield,
  Moon,
  Network,
  RefreshCw,
  Server,
  Settings2,
  Sun,
  UserRound,
} from "@lucide/vue";
import BrandMark from "../shared/ui/BrandMark.vue";
import NetworkScene from "../shared/ui/NetworkScene.vue";
import { provideClient } from "./composables/useClient";
import LoginPage from "./pages/LoginPage.vue";
import ConnectionPage from "./pages/ConnectionPage.vue";
import NodesPage from "./pages/NodesPage.vue";
import PeersPage from "./pages/PeersPage.vue";
import ForwardsPage from "./pages/ForwardsPage.vue";
import SettingsPage from "./pages/SettingsPage.vue";
import AccountDialog from "./components/AccountDialog.vue";
import DetailsDialog from "./components/DetailsDialog.vue";
import UpdateDialog from "./components/UpdateDialog.vue";
import StatusNotice from "./components/StatusNotice.vue";
import type { ClientPage } from "./types/client";
import { APP_VERSION } from "./version";

const {
  status,
  starting,
  unavailable,
  syncing,
  refresh,
  page,
  panel,
  connected,
  connecting,
  disconnecting,
  connectionLabel,
  availableNodes,
  lastUpdated,
  notice,
  chooseTheme,
  dark,
} = provideClient();

const navigation = {
  connection: { title: "网络连接", icon: Shield, component: ConnectionPage },
  nodes: { title: "连接节点", icon: Server, component: NodesPage },
  peers: { title: "设备互联", icon: Network, component: PeersPage },
  forwards: {
    title: "端口转发",
    icon: ArrowRightLeft,
    component: ForwardsPage,
  },
  settings: { title: "偏好设置", icon: Settings2, component: SettingsPage },
} satisfies Record<
  ClientPage,
  { title: string; icon: typeof Shield; component: unknown }
>;
const ready = computed(() => !starting.value && status.value.authenticated);
const current = computed(() => navigation[page.value]);
const index = computed(() => Object.keys(navigation).indexOf(page.value));
const initial = computed(() =>
  Array.from(status.value.username ?? "")[0]?.toUpperCase(),
);
const title = ref<HTMLElement>();
const main = ref<HTMLElement>();
const updated = computed(() =>
  lastUpdated.value?.toLocaleTimeString("zh-CN", { hour12: false }),
);
const updateAvailable = computed(() =>
  ["ready", "available", "downloading"].includes(
    status.value.clientUpdate.state,
  ),
);
watch([page, ready], async () => {
  await nextTick();
  main.value?.scrollTo(0, 0);
  title.value?.focus({ preventScroll: true });
});
</script>

<template>
  <div class="client" :class="{ workspace: ready }">
    <a class="skip-link" href="#main-content">跳到主要内容</a>
    <aside v-if="ready" aria-label="客户端导航">
      <BrandMark />
      <nav aria-label="主要导航" :style="{ '--active': index }">
        <button
          v-for="(item, id) in navigation"
          :key="id"
          :aria-label="item.title"
          :aria-current="page === id ? 'page' : undefined"
          @click="page = id"
        >
          <component :is="item.icon" :size="19" aria-hidden="true" /><span>{{
            item.title
          }}</span>
          <span
            v-if="id === 'nodes' && availableNodes.length"
            class="nav-count"
            :title="`${availableNodes.length} 个可用入口`"
            >{{
              availableNodes.length > 99 ? "99+" : availableNodes.length
            }}</span
          >
        </button>
      </nav>
      <div class="rail-status">
        <div class="line">
          <span
            class="dot"
            :class="{
              positive: connected && !unavailable && !disconnecting,
              pending: connecting || disconnecting,
              negative: unavailable || status.state === 'error',
            }"
          ></span>
          {{ connectionLabel }}
        </div>
        <span v-if="updated">上次同步 {{ updated }}</span>
      </div>
      <button
        class="account-switch"
        aria-label="查看网络账户"
        :title="status.username || '网络账户'"
        @click="panel = 'account'"
      >
        <span class="avatar"
          ><template v-if="initial">{{ initial }}</template
          ><UserRound v-else :size="17"
        /></span>
        <span class="account-name"
          ><strong>{{ status.username || "网络账户" }}</strong
          ><small>{{
            status.role === "admin" ? "管理员账户" : "网络账户"
          }}</small></span
        >
        <ChevronsUpDown :size="15" />
      </button>
    </aside>
    <NetworkScene v-else class="login-scene" />
    <div class="surface">
      <header class="page-bar">
        <h1 v-if="ready" ref="title" tabindex="-1">{{ current.title }}</h1>
        <BrandMark v-else class="mobile-brand" />
        <div class="actions">
          <button
            v-if="updateAvailable"
            class="link update-shortcut"
            aria-label="查看客户端更新"
            @click="panel = 'update'"
          >
            <ArrowDownToLine :size="17" /><span>{{
              status.clientUpdate.ready
                ? "更新已就绪"
                : status.clientUpdate.state === "downloading"
                  ? "更新下载中"
                  : "发现新版本"
            }}</span>
          </button>
          <button
            v-if="ready && page === 'connection'"
            class="link details-link"
            @click="panel = 'details'"
          >
            <Activity :size="16" />连接详情
          </button>
          <button
            class="icon-button theme-toggle"
            :aria-label="dark ? '切换浅色主题' : '切换深色主题'"
            :title="dark ? '切换浅色主题' : '切换深色主题'"
            @click="chooseTheme(dark ? 'light' : 'dark', $event)"
          >
            <Sun v-if="dark" :size="19" class="theme-glyph" /><Moon
              v-else
              :size="19"
              class="theme-glyph"
            />
          </button>
          <button
            v-if="ready"
            class="icon-button mobile-account"
            aria-label="查看网络账户"
            @click="panel = 'account'"
          >
            <UserRound :size="19" />
          </button>
        </div>
      </header>
      <main v-if="starting" id="main-content" class="auth-shell">
        <div v-if="unavailable" class="auth-view">
          <h1>无法连接后台服务</h1>
          <p>{{ unavailable }}</p>
          <button class="button primary" :disabled="syncing" @click="refresh">
            <RefreshCw :size="16" :class="{ spin: syncing }" />重新连接服务
          </button>
        </div>
        <div v-else class="loading" role="status">
          <LoaderCircle :size="27" class="spin" />
          <h1>正在恢复登录状态</h1>
        </div>
      </main>
      <main
        v-else-if="!status.authenticated"
        id="main-content"
        class="auth-shell"
      >
        <LoginPage />
      </main>
      <main v-else id="main-content" ref="main" tabindex="-1">
        <div class="page-body">
          <div v-if="unavailable" class="service-warning">
            <StatusNotice
              kind="warning"
              :text="unavailable"
              summary-text="后台服务暂时不可达，当前显示上次已知状态。"
            />
            <button class="button" :disabled="syncing" @click="refresh">
              重新同步
            </button>
          </div>
          <StatusNotice
            v-if="notice && page !== 'connection'"
            :kind="notice.kind"
            :text="notice.text"
            closable
            @close="notice = null"
          />
          <StatusNotice
            v-if="status.portForwardFirewallWarning"
            kind="warning"
            :text="status.portForwardFirewallWarning"
            summary-text="Windows 防火墙规则未同步，请检查端口映射的目标端口放行设置。"
          />
          <div :key="page" class="page-view" :class="`view-${page}`">
            <component :is="current.component" />
          </div>
        </div>
      </main>
      <footer v-if="!ready" class="version-line">
        <span>Windows 客户端 · v{{ APP_VERSION }}</span>
        <button
          v-if="!starting && !updateAvailable"
          class="link"
          @click="panel = 'update'"
        >
          客户端更新
        </button>
      </footer>
    </div>
    <UpdateDialog v-if="panel === 'update'" />
    <DetailsDialog v-else-if="ready && panel === 'details'" />
    <AccountDialog v-else-if="ready && panel" />
  </div>
</template>
