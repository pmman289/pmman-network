<script setup lang="ts">
import { ElMessage } from 'element-plus';
import { api } from '../../api/admin';
import { useRead } from '../../composables/useAdmin';
import { downloadFile } from '../../utils/files';
const props = defineProps<{ nodeId: string }>();
const {
  data: birdConfig,
  loading: birdLoading,
  error: birdError,
  refresh,
} = useRead(() => api.nodeBirdConfig(props.nodeId));
void refresh();
async function copyBirdText(value: string) {
  try {
    await navigator.clipboard.writeText(value);
    ElMessage.success('已复制配置');
  } catch {
    ElMessage.error('复制失败，请手动选择文本复制');
  }
}
function downloadBirdConfig() {
  if (birdConfig.value) downloadFile(birdConfig.value.fileName, birdConfig.value.config);
}
</script>
<template>
  <div>
    <el-alert
      title="主控不会自动修改节点上的 BIRD"
      description="请登录节点，确认现有 bird.conf、OSPF 邻居和策略路由后，再安装或调整下面的模板。"
      type="warning"
      :closable="false"
      show-icon
    />
    <div class="bird-toolbar">
      <el-button :loading="birdLoading" @click="refresh"> 刷新模板 </el-button>
      <el-button :disabled="!birdConfig" @click="birdConfig && copyBirdText(birdConfig.config)">
        复制 BIRD 配置
      </el-button>
      <el-button type="primary" :disabled="!birdConfig" @click="downloadBirdConfig">
        下载配置文件
      </el-button>
    </div>
    <el-alert v-if="birdError" :title="birdError" type="error" :closable="false" show-icon />
    <el-skeleton v-if="birdLoading" :rows="8" animated />
    <template v-else-if="birdConfig">
      <el-descriptions :column="1" border class="bird-summary">
        <el-descriptions-item label="WireGuard 接口">
          <code>{{ birdConfig.interface || '未获取' }}</code>
        </el-descriptions-item>
        <el-descriptions-item label="返回路由表">
          <code>{{ birdConfig.routeTable || '未配置' }}</code>
        </el-descriptions-item>
        <el-descriptions-item label="模板状态">
          <el-tag :type="birdConfig.ready ? 'success' : 'warning'">
            {{ birdConfig.ready ? '可直接使用' : '需要替换占位值' }}
          </el-tag>
        </el-descriptions-item>
        <el-descriptions-item label="配置文件">
          <code>{{ birdConfig.fileName }}</code>
        </el-descriptions-item>
      </el-descriptions>
      <el-alert
        v-for="warning in birdConfig.warnings"
        :key="warning"
        :title="warning"
        type="warning"
        :closable="false"
        show-icon
      />
      <el-form-item label="pmman_network.conf">
        <el-input :model-value="birdConfig.config" type="textarea" :rows="14" readonly />
      </el-form-item>
      <el-form-item label="IPv4 OSPF export 规则">
        <el-input
          :model-value="birdConfig.ospfIpv4FilterSnippet"
          type="textarea"
          :rows="2"
          readonly
        />
      </el-form-item>
      <el-form-item label="IPv6 OSPF export 规则">
        <el-input
          :model-value="birdConfig.ospfIpv6FilterSnippet"
          type="textarea"
          :rows="2"
          readonly
        />
      </el-form-item>
      <el-form-item label="安装步骤">
        <el-input
          :model-value="birdConfig.installationSteps.join('\n')"
          type="textarea"
          :rows="6"
          readonly
        />
      </el-form-item>
      <el-form-item label="节点验证命令">
        <el-input
          :model-value="birdConfig.verificationCommands.join('\n')"
          type="textarea"
          :rows="9"
          readonly
        />
      </el-form-item>
    </template>
  </div>
</template>
