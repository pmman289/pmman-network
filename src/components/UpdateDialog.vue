<script setup lang="ts">
import { computed } from "vue";
import { ArrowDownToLine, LoaderCircle, RefreshCw } from "@lucide/vue";
import { useClient } from "../composables/useClient";
import { updateStateLabel } from "../utils/presentation";
import { APP_VERSION } from "../version";
import ClientDialog from "./ClientDialog.vue";
import StatusNotice from "./StatusNotice.vue";

const {
  status,
  busy,
  operation,
  connected,
  panel,
  updateError,
  checkUpdate,
  downloadUpdate,
  installUpdate,
  unavailable,
} = useClient();
const update = computed(() => status.value.clientUpdate);
const stage = computed(() => update.value.state);
const title = computed(
  () =>
    ({
      idle: "客户端更新",
      checking: "正在检查更新",
      available: "发现客户端更新",
      current: "客户端更新",
      downloading: "正在下载更新",
      ready: "更新包已准备好",
      error: "更新失败",
    })[stage.value],
);
const installing = computed(() => operation.value === "install_update");
const canDownload = computed(
  () =>
    !!update.value.availableVersion &&
    ["available", "error"].includes(stage.value),
);
</script>

<template>
  <ClientDialog :title="title" close-label="关闭更新窗口" :pending="installing">
    <div class="section-heading">
      <h3>
        {{
          update.availableVersion
            ? `新版本 v${update.availableVersion}`
            : updateStateLabel(update)
        }}
      </h3>
      <p>当前版本 v{{ APP_VERSION }}</p>
    </div>
    <StatusNotice
      v-if="unavailable"
      kind="warning"
      :text="unavailable"
      summary-text="等待后台服务恢复。"
    />
    <StatusNotice
      v-else-if="updateError || stage === 'error'"
      :text="updateError || update.message"
      summary-text="客户端更新未完成，请稍后重试。"
    />
    <p v-if="update.mandatory" class="hint">
      请在下次连接前完成更新。当前连接不会自动断开。
    </p>
    <template v-if="stage === 'downloading'">
      <label class="spread" for="download-progress"
        >正在下载<span>{{ update.progress }}%</span></label
      >
      <progress
        id="download-progress"
        max="100"
        :value="update.progress"
      ></progress>
      <p>关闭此窗口后下载仍会继续。</p>
    </template>
    <p v-else-if="update.ready">
      更新包已下载并通过校验。安装时客户端会退出并重新启动。
    </p>
    <div
      v-if="update.availableVersion && stage !== 'downloading'"
      class="section-heading"
    >
      <h3>更新内容</h3>
      <ul v-if="update.releaseNotes.length" class="notes">
        <li v-for="(note, index) in update.releaseNotes" :key="index">
          {{ note }}
        </li>
      </ul>
      <p v-else>本次更新没有附加说明。</p>
    </div>
    <p v-if="connected && update.ready" class="hint">
      请先断开当前网络连接，再继续安装。
    </p>
    <template #footer>
      <button class="button" :disabled="installing" @click="panel = null">
        {{ update.availableVersion ? "稍后处理" : "关闭" }}
      </button>
      <button
        v-if="update.ready"
        class="button primary"
        :disabled="busy || connected"
        @click="installUpdate"
      >
        <RefreshCw :size="15" :class="{ spin: installing }" />{{
          installing ? "正在安装…" : "退出并更新"
        }}
      </button>
      <button
        v-else-if="canDownload"
        class="button primary"
        :disabled="busy"
        @click="downloadUpdate"
      >
        <ArrowDownToLine :size="16" />{{
          stage === "error" ? "重新下载" : "下载更新"
        }}
      </button>
      <button
        v-else-if="stage !== 'downloading'"
        class="button primary"
        :disabled="busy || stage === 'checking'"
        @click="checkUpdate"
      >
        <LoaderCircle v-if="stage === 'checking'" :size="16" class="spin" />{{
          stage === "checking" ? "检查中…" : "检查更新"
        }}
      </button>
    </template>
  </ClientDialog>
</template>
