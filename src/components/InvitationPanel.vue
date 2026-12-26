<script setup lang="ts">
import {
  computed,
  nextTick,
  onMounted,
  onUnmounted,
  ref,
  shallowRef,
} from "vue";
import { Copy, Plus, RefreshCw } from "@lucide/vue";
import {
  grantSummary,
  invitationStates,
  type CreatedInvitation,
  type Invitation,
  type InvitationPage,
  type InvitationPolicyView,
  type InvitationRegistration,
} from "../../shared/invitations";
import { useClient } from "../composables/useClient";
import { useCopy } from "../composables/useCopy";
import { errorText } from "../utils/presentation";
import StatusNotice from "./StatusNotice.vue";

const { busy, invitationRequest } = useClient();
const { feedback, copy } = useCopy();
const tabs = { codes: "邀请码", records: "邀请记录" };
type Tab = keyof typeof tabs;
const tab = ref<Tab>("codes");
const policy = shallowRef<InvitationPolicyView>();
const codes = shallowRef<InvitationPage<Invitation>>();
const records = shallowRef<InvitationPage<InvitationRegistration>>();
const result = computed(() =>
  tab.value === "codes" ? codes.value : records.value,
);
const created = shallowRef<
  (CreatedInvitation & { registration_url?: string }) | null
>(null);
const codeField = ref<HTMLInputElement>();
const loading = ref(false);
const revoking = ref("");
const error = ref("");
const blocked = computed(() => loading.value || busy.value);
const eligible = computed(
  () => policy.value?.account_enabled && policy.value.policy.enabled,
);
const canCreate = computed(
  () =>
    eligible.value &&
    Boolean(policy.value?.remaining_unused) &&
    Boolean(policy.value?.remaining_today),
);
let alive = true;

function localDate(value: string | null) {
  return value
    ? new Date(value).toLocaleString("zh-CN", { hour12: false })
    : "长期有效";
}
async function action(work: () => Promise<void>) {
  if (blocked.value) return;
  error.value = "";
  loading.value = true;
  try {
    await work();
  } catch (e) {
    if (alive) error.value = errorText(e);
  } finally {
    if (alive) loading.value = false;
  }
}
async function read(target: Tab, page: number) {
  const summary = await invitationRequest({ operation: "policy" });
  if (!alive) return;
  if (summary.type !== "policy") throw new Error("邀请策略读取失败。");
  policy.value = summary.data;
  const response = await invitationRequest({
    operation: target === "codes" ? "list" : "registrations",
    query: { page, page_size: 20 },
  });
  if (!alive) return;
  if (target === "codes" && response.type === "list")
    codes.value = response.data;
  else if (target === "records" && response.type === "registrations")
    records.value = response.data;
  else throw new Error("邀请列表读取失败。");
  revoking.value = "";
  tab.value = target;
}
function load(target: Tab = tab.value, page = result.value?.page ?? 1) {
  return action(() => read(target, page));
}
function generate() {
  if (!canCreate.value || created.value) return;
  return action(async () => {
    const response = await invitationRequest({ operation: "create" });
    if (!alive) return;
    if (response.type !== "created" || !response.data.code)
      throw new Error("未收到完整邀请码，请刷新列表核对生成结果。");
    created.value = response.data;
    feedback.value = "";
    await nextTick();
    codeField.value?.focus();
    if (alive) await read("codes", 1);
  });
}
function revoke() {
  if (!revoking.value) return;
  return action(async () => {
    const response = await invitationRequest({
      operation: "revoke",
      id: revoking.value,
    });
    if (!alive) return;
    if (response.type !== "revoked")
      throw new Error("未能确认撤销结果，请刷新列表。");
    revoking.value = "";
    await read("codes", codes.value?.page ?? 1);
  });
}
onMounted(() => void load());
onUnmounted(() => {
  alive = false;
  created.value = null;
});
</script>
<template>
  <section aria-label="邀请管理" class="stack">
    <StatusNotice v-if="error" :text="error" closable @close="error = ''" />
    <div v-if="created" class="created stack">
      <strong>邀请码已生成，仅显示一次</strong>
      <div class="field">
        <label for="created-invitation">邀请码</label>
        <div class="line">
          <input
            id="created-invitation"
            ref="codeField"
            class="mono"
            :value="created.code"
            readonly
            autocomplete="off"
          />
          <button class="button" @click="copy(created.code, '邀请码')">
            <Copy :size="15" />复制邀请码
          </button>
        </div>
      </div>
      <div v-if="created.registration_url" class="field">
        <label for="created-link">注册链接</label>
        <div class="line">
          <input
            id="created-link"
            class="mono"
            :value="created.registration_url"
            readonly
            autocomplete="off"
          />
          <button
            class="button"
            @click="copy(created.registration_url, '注册链接')"
          >
            <Copy :size="15" />复制链接
          </button>
        </div>
      </div>
      <span v-if="feedback" class="feedback" role="status">{{ feedback }}</span>
      <div class="actions">
        <button class="button primary" @click="created = null">
          已保存，关闭
        </button>
      </div>
    </div>
    <template v-else>
      <div v-if="policy" class="section-heading">
        <div class="spread">
          <h3>{{ eligible ? "邀请额度" : "尚未获得邀请权限" }}</h3>
          <span v-if="eligible"
            >未使用 {{ policy.unused }} / {{ policy.policy.max_unused }} · 今日
            {{ policy.generated_today }} / {{ policy.policy.daily_limit }}</span
          >
        </div>
        <template v-if="eligible">
          <p>
            邀请码 {{ policy.policy.valid_days }} 天有效，今日额度于
            {{ localDate(policy.resets_at) }} 重置。
          </p>
          <p>受邀权限为{{ grantSummary(policy.policy.grant) }}。</p>
          <p v-if="!canCreate" class="hint">
            {{
              policy.remaining_unused
                ? "今日生成额度已用完。"
                : "未使用的邀请码已达上限。"
            }}
          </p>
        </template>
      </div>
      <div class="spread">
        <div class="tabs" role="group" aria-label="邀请管理分类">
          <button
            v-for="(text, id) in tabs"
            :key="id"
            :aria-pressed="tab === id"
            :disabled="blocked"
            @click="load(id, 1)"
          >
            {{ text }}
          </button>
        </div>
        <div class="actions">
          <button
            class="icon-button"
            aria-label="刷新"
            :disabled="blocked"
            @click="load()"
          >
            <RefreshCw :class="{ spin: loading }" :size="16" />
          </button>
          <button
            class="button primary"
            :disabled="blocked || !canCreate || Boolean(revoking)"
            @click="generate"
          >
            <Plus :size="15" />生成邀请码
          </button>
        </div>
      </div>
      <p v-if="loading" role="status">正在同步邀请信息…</p>
      <ul v-if="tab === 'codes'" class="rows">
        <li v-for="item in codes?.items" :key="item.id">
          <div class="spread">
            <div class="grow">
              <strong class="mono">{{ item.prefix }}…</strong> ·
              {{ invitationStates[item.state] }}
              <small
                >创建于 {{ localDate(item.created_at) }} · 到期
                {{ localDate(item.expires_at) }}</small
              >
            </div>
            <button
              v-if="
                item.source === 'user' &&
                !['used', 'revoked'].includes(item.state) &&
                revoking !== item.id
              "
              class="link destructive"
              :disabled="blocked"
              @click="revoking = item.id"
            >
              撤销
            </button>
          </div>
          <div
            v-if="revoking === item.id"
            class="spread confirm-revoke"
            role="alert"
          >
            <p>撤销后不可恢复，已注册用户不受影响。</p>
            <div class="actions">
              <button class="button" :disabled="blocked" @click="revoking = ''">
                取消
              </button>
              <button class="button danger" :disabled="blocked" @click="revoke">
                确认撤销
              </button>
            </div>
          </div>
        </li>
        <li v-if="codes && !codes.items.length">暂无邀请码</li>
      </ul>
      <ul v-else class="rows">
        <li v-for="item in records?.items" :key="item.id">
          <strong>{{ item.username }}</strong> ·
          {{ localDate(item.created_at) }}
          <small>{{ item.prefix }}… · {{ grantSummary(item.grant) }}</small>
        </li>
        <li v-if="records && !records.items.length">暂无邀请记录</li>
      </ul>
      <div v-if="result" class="spread pagination">
        <button
          class="button"
          :disabled="blocked || result.page <= 1"
          @click="load(tab, result.page - 1)"
        >
          上一页
        </button>
        <small>第 {{ result.page }} 页 · {{ result.total }} 条</small>
        <button
          class="button"
          :disabled="blocked || result.page * result.page_size >= result.total"
          @click="load(tab, result.page + 1)"
        >
          下一页
        </button>
      </div>
    </template>
  </section>
</template>
