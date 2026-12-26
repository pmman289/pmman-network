<script setup lang="ts">
import { ElTableColumn } from 'element-plus';
import type { Node, Device } from '../types';
import { computed } from 'vue';
import { Right } from '@element-plus/icons-vue';
import PageHeading from '../components/PageHeading.vue';
import { overviewSnapshot } from '../api/resources';
import { usePage, formatDate, formatLastActivity } from '../composables/useAdmin';
import { duration, deviceLabel, lastActive, nodeState, nodeTone, nodeLabel } from '../utils/status';
const { data, store } = usePage<Awaited<ReturnType<typeof overviewSnapshot>> | null>(
  null,
  overviewSnapshot,
);
const recent = computed(() => lastActive(data.value?.devices ?? []));
const metrics = computed(() => data.value?.metrics);
const activity = computed(() => {
  const count = new Map<string, number>();
  for (const device of data.value?.devices ?? []) {
    if (device.status === 'active') count.set(device.node_id, (count.get(device.node_id) ?? 0) + 1);
  }
  return count;
});
const stats = computed(() => {
  if (!data.value) return [];
  const { users, nodes, devices, pools } = data.value;
  const active = devices.filter((d) => d.status === 'active').length;
  return [
    {
      label: '在线节点',
      value: nodes.filter((n) => nodeState(n) === 'online').length,
      note: `共 ${nodes.length} 个物理节点`,
      path: '/nodes',
    },
    { label: '活动连接', value: active, note: `共 ${devices.length} 条设备租约`, path: '/devices' },
    {
      label: '用户总数',
      value: users.length,
      note: `${users.filter((u) => u.enabled).length} 个已启用`,
      path: '/users',
    },
    { label: '地址池', value: pools.pools.length, note: '双栈独立分配', path: '/address-pools' },
  ];
});
const families = computed(() => {
  const pools = data.value?.pools;
  if (!pools) return [];
  return (['ipv4', 'ipv6'] as const).map((f) => {
    const id = f === 'ipv4' ? pools.ipv4_pool_id : pools.ipv6_pool_id;
    const primary = pools.pools.find((p) => p.pool_id === id);
    const sum = (key: 'available' | 'capacity' | 'releasing') =>
      pools.pools.reduce((n, p) => n + BigInt(p[f][key]), 0n);
    const available = sum('available');
    const capacity = sum('capacity');
    return {
      label: f === 'ipv4' ? 'IPv4' : 'IPv6',
      name: primary?.name ?? '未设置',
      available: available.toLocaleString('zh-CN'),
      capacity: capacity.toLocaleString('zh-CN'),
      releasing: sum('releasing').toLocaleString('zh-CN'),
      remaining: capacity > 0n ? Number((available * 10000n) / capacity) / 100 : 0,
    };
  });
});

const NodeColumn = ElTableColumn<Node>;
const DeviceColumn = ElTableColumn<Device>;
</script>
<template>
  <PageHeading title="运行概览" description="查看连接状态、节点心跳与双栈地址余量。" />
  <el-skeleton v-if="!data && store.loading" :rows="10" animated />
  <template v-if="data">
    <el-card shadow="never" class="metric-band">
      <div class="metrics">
        <router-link v-for="stat in stats" :key="stat.path" :to="stat.path">
          <span
            >{{ stat.label }}<el-icon><Right /></el-icon
          ></span>
          <strong>{{ stat.value.toLocaleString('zh-CN') }}</strong>
          <small>{{ stat.note }}</small>
        </router-link>
      </div>
    </el-card>
    <div class="overview-grid">
      <el-card shadow="never">
        <template #header
          ><div class="card-heading">
            <h2>节点状态</h2>
            <router-link to="/nodes">管理节点</router-link>
          </div></template
        >
        <el-table
          :scrollbar-tabindex="0"
          :data="data.nodes"
          row-key="nodeId"
          max-height="365"
          empty-text="尚未接入节点"
        >
          <NodeColumn label="物理节点" min-width="164">
            <template #default="{ row }"
              ><div class="cell-primary">{{ row.name }}</div>
              <div class="cell-secondary">
                {{ row.region || '未设置区域' }} · {{ row.nodeId }}
              </div></template
            >
          </NodeColumn>
          <NodeColumn label="状态" width="116"
            ><template #default="{ row }"
              ><el-tag :type="nodeTone(row)" size="small">{{ nodeLabel(row) }}</el-tag></template
            ></NodeColumn
          >
          <NodeColumn label="活动连接" width="90" align="right"
            ><template #default="{ row }">{{ activity.get(row.nodeId) ?? 0 }}</template></NodeColumn
          >
          <NodeColumn label="最后心跳" min-width="173"
            ><template #default="{ row }">{{
              row.registered ? formatDate(row.lastSeenAt) : '尚未注册'
            }}</template></NodeColumn
          >
        </el-table>
      </el-card>
      <el-card shadow="never">
        <template #header
          ><div class="card-heading">
            <h2>地址余量</h2>
            <router-link to="/address-pools">管理地址池</router-link>
          </div></template
        >
        <div v-for="f in families" :key="f.label" class="family">
          <div class="card-heading">
            <b>{{ f.label }}</b
            ><span class="muted">主池 · {{ f.name }}</span>
          </div>
          <el-progress
            :percentage="f.remaining"
            :show-text="false"
            :status="f.remaining < 10 ? 'warning' : undefined"
            :aria-label="`${f.label} 可用比例`"
          />
          <div class="break-all">
            <strong>{{ f.available }}</strong> 可用
          </div>
          <div class="muted break-all">总容量 {{ f.capacity }} · 待释放 {{ f.releasing }}</div>
        </div>
      </el-card>
    </div>
    <el-alert
      v-if="data.metricsError"
      type="warning"
      :title="data.metricsError"
      :closable="false"
      class="section-card"
    />
    <el-card v-if="metrics" class="section-card" shadow="never">
      <template #header
        ><div class="card-heading">
          <h2>主控运行指标</h2>
          <span class="muted">本次启动后累计 · 已运行 {{ duration(metrics.uptime_seconds) }}</span>
        </div></template
      >
      <dl class="service-data">
        <div>
          <dt>数据库</dt>
          <dd>
            <el-tag :type="metrics.database_healthy ? 'success' : 'danger'"
              >{{ metrics.database_healthy ? '正常' : '异常' }} · v{{
                metrics.database_schema_version
              }}</el-tag
            >
          </dd>
        </div>
        <div>
          <dt>请求完成 / 处理中</dt>
          <dd>{{ metrics.requests_total }} / {{ metrics.requests_in_flight }}</dd>
        </div>
        <div>
          <dt>平均请求耗时</dt>
          <dd>
            {{
              metrics.requests_total
                ? (metrics.latency_ms_total / metrics.requests_total).toFixed(1) + ' ms'
                : '—'
            }}
          </dd>
        </div>
        <div>
          <dt>HTTP 4xx / 5xx</dt>
          <dd>{{ metrics.responses_4xx }} / {{ metrics.responses_5xx }}</dd>
        </div>
        <div>
          <dt>限流次数</dt>
          <dd>{{ metrics.rate_limited_total }}</dd>
        </div>
      </dl>
    </el-card>
    <el-card shadow="never" class="section-card">
      <template #header
        ><div class="card-heading">
          <h2>最近活动设备</h2>
          <router-link to="/devices">查看全部设备</router-link>
        </div></template
      >
      <el-table
        :scrollbar-tabindex="0"
        :data="recent"
        row-key="device_id"
        empty-text="暂无设备租约"
      >
        <DeviceColumn prop="username" label="用户" min-width="116" show-overflow-tooltip />
        <DeviceColumn prop="node_id" label="连接节点" min-width="124" show-overflow-tooltip />
        <DeviceColumn label="状态" width="100"
          ><template #default="{ row }"
            ><el-tag size="small" :type="row.status === 'active' ? 'success' : 'info'">{{
              deviceLabel(row.status)
            }}</el-tag></template
          ></DeviceColumn
        >
        <DeviceColumn prop="ipv4" label="IPv4" min-width="140" />
        <DeviceColumn prop="ipv6" label="IPv6" min-width="185" show-overflow-tooltip />
        <DeviceColumn label="最后活动" min-width="170"
          ><template #default="{ row }">{{
            formatLastActivity(row.last_seen_at)
          }}</template></DeviceColumn
        >
      </el-table>
    </el-card>
  </template>
</template>
<style scoped>
.metrics,
.overview-grid,
.service-data {
  display: grid;
  min-width: 0;
}
.metrics {
  grid-template-columns: repeat(4, minmax(0, 1fr));
}
.metrics a {
  position: relative;
  display: grid;
  gap: 4px;
  padding: 0 clamp(16px, 2vw, 32px);
  color: var(--ink);
  text-decoration: none;
  border-right: 1px solid var(--line);
}
.metrics a:first-child {
  padding-left: 4px;
}
.metrics a:last-child {
  border: 0;
}
.metrics a > span {
  display: flex;
  align-items: center;
  gap: 6px;
  font-weight: 500;
}
.metrics a:hover span,
.metrics .el-icon {
  color: var(--el-color-primary);
}
.metrics strong {
  font-size: 32px;
  font-weight: 600;
  line-height: 1.3;
  letter-spacing: -0.025em;
  font-variant-numeric: tabular-nums;
}
.metrics small,
dt {
  color: var(--muted);
  font-size: 13px;
}
.overview-grid {
  grid-template-columns: minmax(0, 1.85fr) minmax(305px, 1fr);
  gap: 18px;
  margin-top: 18px;
}
.overview-grid > .el-card {
  min-width: 0;
  margin-top: 0;
}
.card-heading a {
  font-size: 13px;
  font-weight: 500;
  text-decoration: none;
}
.card-heading a:hover {
  text-decoration: underline;
}
.family .el-progress {
  margin-block: 10px;
}
.family .card-heading {
  gap: 4px;
  overflow-wrap: anywhere;
}
.family + .family {
  border-top: 1px solid var(--line);
  margin-top: 17px;
  padding-top: 16px;
}
.service-data {
  margin: 0;
  grid-template-columns: repeat(auto-fit, minmax(130px, 1fr));
  gap: 16px;
}
dd {
  margin: 5px 0 0;
  font-size: 16px;
  font-weight: 550;
}
@media (max-width: 1170px) {
  .overview-grid {
    grid-template-columns: 1fr;
  }
}
@media (max-width: 660px) {
  .metrics {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 20px 0;
  }
  .metrics a:nth-child(odd) {
    padding-left: 2px;
  }
  .metrics a:nth-child(even) {
    border: 0;
  }
  .metrics strong {
    font-size: 26px;
  }
}
</style>
