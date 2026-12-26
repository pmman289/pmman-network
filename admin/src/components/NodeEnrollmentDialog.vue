<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue';
import { ElMessage, type FormInstance, type FormRules } from 'element-plus';
import { api } from '../api/admin';
import { useMutation, messageOf } from '../composables/useAdmin';
import type { NodeEnrollment } from '../types';
import {
  routeTableRule,
  buildNetwork,
  networkDraft,
  checkIdentity,
  checkEndpoints,
} from '../utils/nodeNetwork';
import { validIP, endpointPort } from '../utils/validation';
import {
  deploymentDefaults,
  interfacePattern,
  nodeIdPattern,
  masterOrigin,
  environmentFile,
  deploymentScript,
} from '../utils/enrollment';
import { downloadFile } from '../utils/files';
import NetworkFields from './nodes/NetworkFields.vue';
const visible = defineModel<boolean>({ required: true });
const { saving, run, failure } = useMutation();
const formRef = ref<FormInstance>();
const result = ref<NodeEnrollment | null>(null);
const downloaded = ref(false);
const tab = ref('basic');
const form = reactive(deploymentDefaults(window.location.origin));
const network = ref(networkDraft());
const resourceWarning = ref('');
const localMaster = computed(() => {
  try {
    return ['localhost', '127.0.0.1', '[::1]'].includes(new URL(form.master_url).hostname);
  } catch {
    return false;
  }
});
let resourceRequest = 0;
async function checkResource(request: number) {
  try {
    const release = await api.nodeRelease();
    if (request === resourceRequest && !release)
      resourceWarning.value =
        '主控还没有节点安装包。可以先预建节点，待管理员部署节点资源清单后再运行脚本。';
  } catch {
    if (request === resourceRequest)
      resourceWarning.value = '暂时无法确认主控的节点安装包，请在执行脚本前检查节点资源。';
  }
}
watch(visible, (open) => {
  result.value = null;
  downloaded.value = false;
  failure.value = '';
  resourceRequest++;
  resourceWarning.value = '';
  if (!open) return;
  void checkResource(resourceRequest);
  tab.value = 'basic';
  Object.assign(form, deploymentDefaults(window.location.origin));
  network.value = networkDraft();
});
const rules: FormRules = {
  node_id: [
    {
      required: true,
      pattern: nodeIdPattern,
      message: '请填写 1 至 64 位字母、数字、短横线或下划线，legacy 为保留名称',
      trigger: 'blur',
    },
  ],
  name: [{ required: true, whitespace: true, message: '请输入节点名称', trigger: 'blur' }],
  route_table: [routeTableRule],
  interface: [
    {
      required: true,
      pattern: interfacePattern,
      message: '接口名限 1 至 15 位，使用字母、数字、下划线开头，不能用 lo',
      trigger: 'blur',
    },
  ],
  master_url: [
    {
      required: true,
      validator: (_r, value: string, done) => {
        try {
          masterOrigin(value);
          done();
        } catch {
          done(new Error('请填写 HTTPS 根地址，仅本机回环可用 HTTP'));
        }
      },
      trigger: 'blur',
    },
  ],
  probe_listen: [
    {
      required: true,
      validator: (_r, value: string, done) =>
        done(
          endpointPort(value.trim(), true) ? undefined : new Error('请填写 IP:端口 或 [IPv6]:端口'),
        ),
      trigger: 'blur',
    },
  ],
  probe_endpoint: [{ required: true, message: '请填写 UDP 探测公网地址', trigger: 'blur' }],
  wireguard_endpoint: [
    { required: true, message: '请填写 WireGuard 公网接入地址', trigger: 'blur' },
  ],
};
async function create() {
  if (saving.value || result.value) return;
  failure.value = '';
  if (!(await formRef.value?.validate().catch(() => false))) {
    tab.value = 'basic';
    return;
  }
  try {
    checkIdentity(form.name, form.region);
    checkEndpoints(form.wireguard_endpoint.trim(), form.probe_endpoint.trim());
    if (
      endpointPort(form.wireguard_endpoint.trim()) === endpointPort(form.probe_listen.trim(), true)
    )
      throw new Error('WireGuard 与 UDP 探测不能使用相同监听端口');
  } catch (error) {
    failure.value = messageOf(error);
    tab.value = 'basic';
    return;
  }
  try {
    const config = buildNetwork(network.value);
    if (!config.gateway_ipv4 || !config.gateway_ipv6)
      throw new Error('请填写节点实际的 IPv4 和 IPv6 网关地址及 CIDR 前缀');
    if ([4, 6].some((family) => config.dns_servers.filter((ip) => validIP(ip, family)).length > 1))
      throw new Error('每种地址族最多配置一个 DNS 监听地址');
    const payload = {
      node_id: form.node_id,
      name: form.name.trim(),
      region: form.region.trim() || null,
      route_table: form.route_table.trim() || null,
      connectable: form.connectable,
      wireguard_interface: form.interface,
      network: config,
    };
    await run(
      () => api.enrollNode(payload),
      '接入记录已创建，请保存部署配置',
      (data) => {
        result.value = data;
      },
    );
  } catch (error) {
    failure.value = messageOf(error);
    tab.value = 'network';
  }
}
function download(script: boolean) {
  if (!result.value) return;
  try {
    const id = result.value.node.nodeId;
    if (script)
      downloadFile(
        id + '-deploy.sh',
        deploymentScript(result.value, form),
        'text/x-shellscript;charset=utf-8',
      );
    else downloadFile(id + '.env', environmentFile(result.value, form));
    downloaded.value = true;
  } catch (cause) {
    ElMessage.error(messageOf(cause, '下载失败'));
  }
}
</script>
<template>
  <el-dialog
    v-model="visible"
    title="接入节点"
    width="720px"
    :close-on-click-modal="false"
    :close-on-press-escape="!saving"
    :show-close="!saving"
    destroy-on-close
  >
    <el-alert
      v-if="resourceWarning"
      :title="resourceWarning"
      type="warning"
      :closable="false"
      show-icon
    />
    <template v-if="!result">
      <el-alert v-if="failure" :title="failure" type="error" :closable="false" role="alert" />
      <el-form
        ref="formRef"
        :model="form"
        :rules="rules"
        label-position="top"
        :disabled="saving"
        @submit.prevent="create"
      >
        <el-tabs v-model="tab">
          <el-tab-pane name="basic" label="基础信息">
            <div class="form-grid">
              <el-form-item label="节点 ID" prop="node_id"
                ><el-input v-model.trim="form.node_id" placeholder="例如 gz-01" maxlength="64"
              /></el-form-item>
              <el-form-item label="节点名称" prop="name"
                ><el-input v-model="form.name" placeholder="例如 广州节点 01" maxlength="128"
              /></el-form-item>
              <el-form-item label="区域"
                ><el-input v-model="form.region" maxlength="128"
              /></el-form-item>
              <el-form-item label="返回路由表" prop="route_table"
                ><el-input v-model.trim="form.route_table" placeholder="留空不安装路由"
              /></el-form-item>
            </div>
            <el-form-item label="主控地址" prop="master_url"
              ><el-input v-model.trim="form.master_url" />
              <div v-if="localMaster" class="form-help">
                回环地址仅供同机节点使用。部署到其他主机时，请改填节点可访问的主控 HTTPS 地址。
              </div>
            </el-form-item>
            <div class="form-grid">
              <el-form-item label="WireGuard 公网接入地址" prop="wireguard_endpoint"
                ><el-input
                  v-model.trim="form.wireguard_endpoint"
                  placeholder="node.example.com:51820"
              /></el-form-item>
              <el-form-item label="UDP 探测公网地址" prop="probe_endpoint"
                ><el-input v-model.trim="form.probe_endpoint" placeholder="node.example.com:51840"
              /></el-form-item>
              <el-form-item label="WireGuard 接口名称" prop="interface"
                ><el-input v-model.trim="form.interface" />
                <div class="form-help">
                  请使用未占用的新接口名，脚本会检查接口和两个本机 UDP 端口。
                </div></el-form-item
              >
              <el-form-item label="UDP 探测监听" prop="probe_listen"
                ><el-input v-model.trim="form.probe_listen"
              /></el-form-item>
            </div>
            <el-form-item label="允许客户端连接"
              ><el-switch v-model="form.connectable" />
              <div class="form-help">
                关闭后仅用作端口转发入口。节点会自动创建 WireGuard 接口并生成密钥。
              </div></el-form-item
            >
          </el-tab-pane>
          <el-tab-pane name="network" label="网络与 DNS">
            <NetworkFields v-model="network" enrolling />
            <p class="form-help">请填写接口的实际地址。境外分流由客户端内置双栈规则生成。</p>
          </el-tab-pane>
        </el-tabs>
      </el-form>
    </template>
    <template v-else>
      <el-alert
        title="专属凭据仅展示一次"
        description="下载文件含节点凭据，请妥善保管。遗失后请取消待接入记录并重新创建。"
        type="warning"
        :closable="false"
        show-icon
      />
      <el-descriptions :column="1" border class="node-details">
        <el-descriptions-item label="节点 ID">{{ result.node.nodeId }}</el-descriptions-item>
        <el-descriptions-item label="接入状态"
          ><el-tag type="info">待节点注册</el-tag></el-descriptions-item
        >
        <el-descriptions-item label="专属凭据"
          ><el-input
            :model-value="result.node_token"
            type="password"
            readonly
            autocomplete="off"
            show-password
            aria-label="节点专属凭据"
        /></el-descriptions-item>
      </el-descriptions>
      <el-steps direction="vertical" :active="downloaded ? 1 : 0">
        <el-step
          title="下载一键部署脚本"
          description="脚本从主控下载并校验节点资源，写入专属服务配置。"
        />
        <el-step
          title="在目标 Linux 节点执行"
          description="以 root 在安装了 WireGuard、iproute2、nftables 和 systemd 的主机运行。共用主机时，先为各节点分配独立的接口、端口、路由标记和表段。"
        />
        <el-step title="刷新节点列表" description="等待注册和首次心跳。" />
      </el-steps>
    </template>
    <template #footer>
      <el-button :disabled="saving" @click="visible = false">{{
        result ? '关闭' : '取消'
      }}</el-button>
      <el-button v-if="!result" type="primary" :loading="saving" @click="create"
        >创建接入配置</el-button
      >
      <template v-else>
        <el-button @click="download(false)">下载环境配置</el-button>
        <el-button type="primary" @click="download(true)">下载一键部署脚本</el-button>
      </template>
    </template>
  </el-dialog>
</template>
