<script setup lang="ts">
import { Monitor, Moon, Sun, Check, ArrowRight, RefreshCw } from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { modesFor } from "../utils/network";
import { updateStateLabel } from "../utils/presentation";
import {
  modeLabels,
  modeDescriptions,
  type AddressFamily,
  type TrafficMode,
} from "../types/client";
import { APP_VERSION } from "../version";

const {
  status,
  locked,
  connected,
  preference,
  settingsSection,
  panel,
  setMode,
  checkUpdate,
  busy,
} = useClient();
const sections = { network: "网络", appearance: "外观", about: "关于" };
const themes = {
  light: { label: "浅色", icon: Sun },
  dark: { label: "深色", icon: Moon },
  system: { label: "跟随系统", icon: Monitor },
};
const families = ["ipv4", "ipv6"] as const;
function current(family: AddressFamily) {
  return family === "ipv4" ? status.value.ipv4Mode : status.value.ipv6Mode;
}
async function change(family: AddressFamily, event: Event) {
  const select = event.currentTarget as HTMLSelectElement;
  const mode = select.value as TrafficMode;
  await setMode(family, mode);
  // A rejected command does not necessarily change the bound value.
  select.value = current(family);
}
</script>

<template>
  <div role="group" aria-label="设置分类" class="tabs">
    <button
      v-for="(title, id) in sections"
      :key="id"
      :aria-pressed="settingsSection === id"
      @click="settingsSection = id"
    >
      {{ title }}
    </button>
  </div>
  <section v-if="settingsSection === 'network'" class="stack">
    <div class="section-heading">
      <h2>网络流量</h2>
      <p>
        {{
          connected
            ? "断开连接后可修改流量模式。"
            : "分别设置 IPv4 和 IPv6 的流量范围。可用模式由管理员授权。"
        }}
      </p>
    </div>
    <div class="rows">
      <div v-for="family in families" :key="family" class="spread setting-row">
        <div class="grow">
          <label :for="`${family}-mode`"
            >{{ family === "ipv4" ? "IPv4" : "IPv6" }} 接入模式</label
          >
          <small>{{ modeDescriptions[current(family)] }}</small>
        </div>
        <select
          :id="`${family}-mode`"
          :value="current(family)"
          :disabled="locked"
          @change="change(family, $event)"
        >
          <option
            v-for="mode in modesFor(status, family)"
            :key="mode"
            :value="mode"
          >
            {{ modeLabels[mode] }}
          </option>
          <option
            v-if="
              connected && !modesFor(status, family).includes(current(family))
            "
            :value="current(family)"
            disabled
          >
            {{ modeLabels[current(family)] }}（本次连接）
          </option>
        </select>
      </div>
    </div>
  </section>
  <section v-else-if="settingsSection === 'appearance'" class="stack">
    <div class="section-heading">
      <h2>外观</h2>
      <p>主题设置仅保存在本机。</p>
    </div>
    <div class="theme-options" role="group" aria-label="主题">
      <button
        v-for="(theme, id) in themes"
        :key="id"
        :aria-pressed="preference === id"
        @click="preference = id"
      >
        <component :is="theme.icon" :size="20" />{{ theme.label }}
        <Check v-if="preference === id" :size="15" />
      </button>
    </div>
  </section>
  <section v-else class="stack">
    <div class="line product-line">
      <img src="/pmman.svg" width="41" height="41" alt="" />
      <div class="section-heading">
        <h2>Pmman Network</h2>
        <p>Windows 客户端 · v{{ APP_VERSION }}</p>
      </div>
    </div>
    <div class="rows">
      <div class="setting-row spread">
        <div class="grow">
          <strong>客户端更新</strong
          ><small
            >{{ updateStateLabel(status.clientUpdate) }}
            <span v-if="status.clientUpdate.availableVersion"
              >· v{{ status.clientUpdate.availableVersion }}</span
            ></small
          >
        </div>
        <button
          v-if="status.clientUpdate.availableVersion"
          class="button"
          @click="panel = 'update'"
        >
          查看更新<ArrowRight :size="15" />
        </button>
        <button
          v-else
          class="button"
          :disabled="busy || status.clientUpdate.state === 'checking'"
          @click="
            panel = 'update';
            checkUpdate();
          "
        >
          <RefreshCw
            :size="15"
            :class="{ spin: status.clientUpdate.state === 'checking' }"
          />检查更新
        </button>
      </div>
      <div class="setting-row spread">
        <div class="grow">
          <strong>连接诊断</strong
          ><small>查看地址、路由、DNS 和流量统计，或上报诊断日志。</small>
        </div>
        <button class="button" @click="panel = 'details'">
          查看连接详情<ArrowRight :size="15" />
        </button>
      </div>
    </div>
  </section>
</template>
