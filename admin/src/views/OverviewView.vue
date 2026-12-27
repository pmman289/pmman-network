<script setup lang="ts">
import { ElTableColumn } from 'element-plus';
import type { Node, Device } from '../types';
import { computed } from 'vue';
import { Right, Connection, Monitor, User, Coin, Timer } from '@element-plus/icons-vue';
import SignalWave from '../../../shared/ui/SignalWave.vue';
import RowIdentity from '../components/RowIdentity.vue';
import { useTableWidth } from '../composables/useTableWidth';
import PageHeading from '../components/PageHeading.vue';
import { overviewSnapshot } from '../api/resources';
import { usePage, formatDate, formatLastActivity } from '../composables/useAdmin';
import {
  duration,
  deviceLabel,
  lastActive,
  nodeState,
  nodeTone,
  nodeLabel,
  reserveRatio,
} from '../utils/status';
const { data, store } = usePage<Awaited<ReturnType<typeof overviewSnapshot>> | null>(
  null,
  overviewSnapshot,
);
const { compact: compactNodes, narrow: narrowNodes } = useTableWidth(550, 380, 'nodeTable');
const { compact: compactDevices, narrow: narrowDevices } = useTableWidth(850, 490, 'deviceTable');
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
      icon: Connection,
      value: nodes.filter((n) => nodeState(n) === 'online').length,
      note: `共 ${nodes.length} 个物理节点`,
      path: '/nodes',
    },
    {
      label: '活动连接',
      icon: Monitor,
      value: active,
      note: `共 ${devices.length} 条设备租约`,
      path: '/devices',
    },
    {
      label: '用户总数',
      icon: User,
      value: users.length,
      note: `${users.filter((u) => u.enabled).length} 个已启用`,
      path: '/users',
    },
    {
      label: '地址池',
      icon: Coin,
      value: pools.pools.length,
      note: '双栈独立分配',
      path: '/address-pools',
    },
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
    const mainAvailable = primary && BigInt(primary[f].available);
    return {
      label: f === 'ipv4' ? 'IPv4' : 'IPv6',
      name: primary?.name,
      primaryAvailable: mainAvailable?.toLocaleString('zh-CN'),
      primaryEmpty: mainAvailable === 0n,
      primaryLow: primary && BigInt(primary[f].available) * 10n < BigInt(primary[f].capacity),
      available: available.toLocaleString('zh-CN'),
      capacity: capacity.toLocaleString('zh-CN'),
      releasing: sum('releasing').toLocaleString('zh-CN'),
      ...reserveRatio(available, capacity),
    };
  });
});

const NodeColumn = ElTableColumn<Node>;
const DeviceColumn = ElTableColumn<Device>;
</script>
<template>
  <PageHeading title="运行概览">
    <span v-if="metrics" class="uptime"
      ><el-icon><Timer /></el-icon>主控已运行 {{ duration(metrics.uptime_seconds) }}</span
    >
  </PageHeading>
  <el-skeleton v-if="!data && store.loading" :rows="10" animated />
  <template v-if="data">
    <div class="metrics">
      <router-link
        v-for="(stat, i) in stats"
        :key="stat.path"
        :to="stat.path"
        :style="{ '--index': i }"
      >
        <SignalWave v-if="i === 0" class="metric-wave" />
        <span class="metric-label">
          <el-icon class="metric-icon"><component :is="stat.icon" /></el-icon>{{ stat.label }}
          <el-icon class="metric-arrow"><Right /></el-icon>
        </span>
        <span class="metric-value">
          <strong :key="stat.value">{{ stat.value.toLocaleString('zh-CN') }}</strong>
          <small>{{ stat.note }}</small>
        </span>
      </router-link>
    </div>
    <div class="overview-grid">
      <el-card shadow="never" class="overview-nodes">
        <template #header>
          <div class="card-heading">
            <h2>节点状态</h2>
            <router-link to="/nodes"
              >管理节点<el-icon><Right /></el-icon
            ></router-link>
          </div>
        </template>
        <el-table
          ref="nodeTable"
          :scrollbar-tabindex="0"
          :data="data.nodes"
          row-key="nodeId"
          :max-height="narrowNodes ? 560 : 384"
          empty-text="尚未接入节点"
        >
          <NodeColumn label="物理节点" :min-width="narrowNodes ? 118 : 164">
            <template #default="{ row }">
              <RowIdentity :name="row.name" :icon="Connection">
                <span>{{ row.region || '未设置区域' }} · {{ row.nodeId }}</span>
              </RowIdentity>
              <div v-if="compactNodes" class="cell-secondary">
                心跳 {{ row.registered ? formatDate(row.lastSeenAt) : '尚未注册' }}
              </div>
            </template>
          </NodeColumn>
          <NodeColumn
            label="状态"
            :width="narrowNodes ? 112 : 118"
            :align="narrowNodes ? 'right' : 'left'"
          >
            <template #default="{ row }">
              <el-tag :type="nodeTone(row)" size="small">{{ nodeLabel(row) }}</el-tag>
              <div v-if="narrowNodes" class="cell-secondary">
                {{ activity.get(row.nodeId) ?? 0 }} 条活动连接
              </div>
            </template>
          </NodeColumn>
          <NodeColumn v-if="!narrowNodes" label="活动连接" width="92" align="center">
            <template #default="{ row }">{{ activity.get(row.nodeId) ?? 0 }}</template>
          </NodeColumn>
          <NodeColumn v-if="!compactNodes" label="最后心跳" min-width="172" align="right">
            <template #default="{ row }">
              {{ row.registered ? formatDate(row.lastSeenAt) : '尚未注册' }}
            </template>
          </NodeColumn>
        </el-table>
      </el-card>
      <el-card shadow="never" class="reserve">
        <template #header>
          <div class="card-heading">
            <h2>
              地址余量<span v-if="data.pools.pools.length > 1" class="muted"> · 全部地址池</span>
            </h2>
            <router-link to="/address-pools"
              >管理地址池<el-icon><Right /></el-icon
            ></router-link>
          </div>
        </template>
        <section v-for="f in families" :key="f.label" class="family" :class="{ low: f.low }">
          <div class="card-heading">
            <h3>{{ f.label }}</h3>
            <span class="muted">主池 · {{ f.name || '未设置' }}</span>
          </div>
          <div class="reserve-body" :class="{ large: f.capacity.length > 17 }">
            <div class="gauge">
              <svg viewBox="0 0 100 100" fill="none" stroke-width="9" aria-hidden="true">
                <circle cx="50" cy="50" r="44" stroke="var(--pn-hover)" />
                <circle
                  cx="50"
                  cy="50"
                  r="44"
                  pathLength="100"
                  stroke="currentColor"
                  stroke-dasharray="100"
                  :stroke-dashoffset="100 - f.remaining"
                  transform="rotate(-90 50 50)"
                />
              </svg>
              <div>
                <b>{{ f.percentage }}</b
                ><small>可用</small>
              </div>
            </div>
            <dl>
              <div>
                <dt>可用</dt>
                <dd>{{ f.available }}</dd>
              </div>
              <div>
                <dt>总容量</dt>
                <dd>{{ f.capacity }}</dd>
              </div>
              <div>
                <dt>待释放</dt>
                <dd>{{ f.releasing }}</dd>
              </div>
            </dl>
          </div>
          <div
            v-if="f.name && (data.pools.pools.length > 1 || f.primaryEmpty || f.primaryLow)"
            class="primary-stock muted"
            :class="{ depleted: f.primaryEmpty, scarce: f.primaryLow }"
          >
            {{
              f.primaryEmpty ? '主池暂无可用地址' : f.primaryLow ? '主池可用不足 10%' : '主池可用'
            }}
            <strong v-if="!f.primaryEmpty">{{ f.primaryAvailable }}</strong>
          </div>
        </section>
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
          <span class="muted">本次启动后累计</span>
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
          <router-link to="/devices"
            >查看全部设备<el-icon><Right /></el-icon
          ></router-link></div
      ></template>
      <el-table
        ref="deviceTable"
        :scrollbar-tabindex="0"
        :data="recent"
        row-key="device_id"
        empty-text="暂无设备租约"
      >
        <DeviceColumn v-if="compactDevices" type="expand" width="36">
          <template #default="{ row }">
            <el-descriptions :column="1" size="small" :label-width="62">
              <el-descriptions-item label="IPv4"
                ><code>{{ row.ipv4 || '—' }}</code></el-descriptions-item
              >
              <el-descriptions-item label="IPv6"
                ><code>{{ row.ipv6 || '—' }}</code></el-descriptions-item
              >
            </el-descriptions>
          </template>
        </DeviceColumn>
        <DeviceColumn label="用户" :min-width="narrowDevices ? 120 : 158">
          <template #default="{ row }">
            <RowIdentity :name="row.username">
              <span v-if="compactDevices">节点 {{ row.node_id }}</span>
            </RowIdentity>
            <div v-if="narrowDevices" class="cell-secondary">
              {{ formatLastActivity(row.last_seen_at) }}
            </div>
          </template>
        </DeviceColumn>
        <DeviceColumn
          v-if="!compactDevices"
          prop="node_id"
          label="连接节点"
          min-width="118"
          show-overflow-tooltip
        />
        <DeviceColumn
          label="状态"
          :width="narrowDevices ? 96 : 105"
          :align="narrowDevices ? 'right' : 'left'"
        >
          <template #default="{ row }">
            <el-tag size="small" :type="row.status === 'active' ? 'success' : 'info'">{{
              deviceLabel(row.status)
            }}</el-tag>
          </template>
        </DeviceColumn>
        <DeviceColumn v-if="!compactDevices" prop="ipv4" label="IPv4" min-width="128" />
        <DeviceColumn
          v-if="!compactDevices"
          prop="ipv6"
          label="IPv6"
          min-width="166"
          show-overflow-tooltip
        />
        <DeviceColumn v-if="!narrowDevices" label="最后活动" min-width="170" align="right">
          <template #default="{ row }">{{ formatLastActivity(row.last_seen_at) }}</template>
        </DeviceColumn>
      </el-table>
    </el-card>
  </template>
</template>
<style scoped>
.uptime {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  color: var(--muted);
  font-size: 13px;
}
.uptime .el-icon {
  font-size: 16px;
}
.metrics,
.overview-grid,
.service-data {
  display: grid;
  min-width: 0;
  gap: 18px;
}
.metrics {
  grid-template-columns: repeat(4, minmax(0, 1fr));
}
.metrics a {
  position: relative;
  isolation: isolate;
  overflow: hidden;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  gap: 16px;
  padding: 18px 20px;
  border-radius: var(--pn-radius);
  border: 1px solid var(--line);
  color: var(--ink);
  background: var(--surface);
  text-decoration: none;
  box-shadow: var(--pn-shadow);
  animation: metric-in 0.42s var(--pn-out) backwards;
  animation-delay: calc(var(--index) * 45ms);
  transition:
    transform 0.25s var(--pn-out),
    box-shadow 0.25s;
}
@keyframes metric-in {
  from {
    transform: translateY(12px);
  }
}
.metrics a:hover {
  transform: translateY(-3px);
  box-shadow: 0 6px 20px #18296612;
}
.metrics a:active {
  transform: translateY(0);
}
.metrics a:first-child {
  background: linear-gradient(117deg, #2342bc, #385ee4 78%, #3654dc);
  color: white;
  border-color: transparent;
}
.metric-wave {
  --wave-ink: white;
  --wave-shift: #adfaff;
  position: absolute;
  right: -66%;
  width: 136%;
  top: 0;
  opacity: 0.52;
  z-index: -1;
  mask-image: linear-gradient(to right, transparent, black 48%);
  transform: rotate(-22deg);
}
.metric-label,
.metric-value {
  display: flex;
  align-items: center;
  gap: 10px;
}
.metric-label {
  font-weight: 550;
}
.metric-value {
  align-items: baseline;
  flex-wrap: wrap;
  gap: 4px 12px;
}
.metric-arrow {
  margin-left: auto;
  color: var(--muted);
  transition: transform 0.24s var(--pn-out);
}
.metrics a:hover .metric-arrow {
  transform: translateX(3px);
}
.metric-icon {
  background: var(--pn-tint);
  color: var(--pn-accent);
  width: 32px;
  height: 32px;
  border-radius: 10px;
  font-size: 18px;
}
.metrics a:first-child .metric-icon {
  background: #ffffff25;
  color: white;
}
.metrics a:first-child .metric-arrow,
.metrics a:first-child small {
  color: #f2f5ff;
}
.metrics a:nth-child(2) .metric-icon {
  color: var(--pn-success);
  background: var(--pn-success-bg);
}
.metrics a:nth-child(3) .metric-icon {
  color: light-dark(#6944c9, #c3afff);
  background: light-dark(#f1ecff, #342d57);
}
.metrics strong {
  font-size: 34px;
  line-height: 1.1;
  letter-spacing: -0.03em;
  font-weight: 650;
  overflow-wrap: anywhere;
  animation: pn-arrive 0.38s var(--pn-out);
}
.metrics small,
dt {
  color: var(--muted);
  font-size: 13px;
}
.overview-grid {
  grid-template-columns: minmax(0, 1.8fr) minmax(336px, 1fr);
  margin-top: 18px;
}
.overview-grid > .el-card {
  min-width: 0;
  margin-top: 0;
}
.overview-nodes :deep(.el-card__body) {
  padding-block: 12px;
}
.card-heading a {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 13px;
  font-weight: 500;
  text-decoration: none;
}
.card-heading a:hover {
  text-decoration: underline;
  text-underline-offset: 3px;
}
.reserve {
  display: flex;
  flex-direction: column;
}
.reserve :deep(.el-card__body) {
  flex: 1;
  display: grid;
  grid-template-rows: auto auto;
  grid-template-columns: minmax(0, 1fr);
  padding-block: 0;
}
.family {
  container-type: inline-size;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 16px;
  padding: 19px 0;
  --track: light-dark(#4569ee, #89a8ff);
}
.family + .family {
  border-top: 1px solid var(--line);
  --track: light-dark(#0dafa2, #49d6bf);
}
.reserve .family.low {
  --track: var(--pn-warn);
}
.family .card-heading {
  gap: 4px;
  overflow-wrap: anywhere;
}
.family h3 {
  font-size: 15px;
}
.primary-stock {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  gap: 4px;
  overflow-wrap: anywhere;
}
.primary-stock.scarce {
  color: var(--pn-warn);
}
.primary-stock.depleted {
  color: var(--pn-danger);
  font-weight: 600;
}
.reserve-body {
  display: flex;
  align-items: center;
  gap: clamp(14px, 2vw, 30px);
}
.gauge {
  flex: none;
  width: 94px;
  display: grid;
  place-items: center;
  text-align: center;
}
.gauge svg,
.gauge > div {
  grid-area: 1/1;
}
.gauge svg {
  width: 100%;
  color: var(--track);
}
.gauge circle:last-child {
  transition: stroke-dashoffset 0.6s var(--pn-out);
  animation: draw 0.8s var(--pn-out);
}
@keyframes draw {
  from {
    stroke-dashoffset: 100;
  }
}
.gauge small {
  display: block;
  color: var(--muted);
  font-size: 12px;
}
.gauge b {
  font-size: 16px;
}
dl,
dd {
  margin: 0;
}
.reserve dl {
  flex: 1;
  min-width: 0;
  display: grid;
  gap: 7px;
}
.reserve dl div {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.reserve dd {
  overflow-wrap: anywhere;
  font-size: 14px;
  font-weight: 600;
}
@container (max-width:384px) {
  .reserve-body.large {
    flex-direction: column;
  }
  .reserve-body.large dl {
    width: 100%;
  }
  .reserve-body.large dd {
    font-size: 13px;
  }
}
.service-data {
  grid-template-columns: repeat(auto-fit, minmax(135px, 1fr));
  gap: 16px;
}
.service-data dd {
  margin-top: 6px;
  font-size: 17px;
  font-weight: 600;
}
@media (max-width: 1220px) {
  .metrics,
  .overview-grid {
    gap: 12px;
  }
  .metrics a {
    padding: 16px;
  }
  .metric-value {
    flex-direction: column;
    gap: 8px;
  }
  .gauge {
    width: 80px;
  }
}
@media (max-width: 1070px) {
  .overview-grid {
    grid-template-columns: minmax(0, 1fr);
  }
  .reserve :deep(.el-card__body) {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    grid-template-rows: auto;
    gap: 24px;
  }
  .family + .family {
    border: 0;
  }
  .service-data {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}
@media (max-width: 730px) {
  .metrics {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .metrics strong {
    font-size: 28px;
  }
  .metrics a {
    padding: 14px;
    gap: 10px;
  }
  .metric-label {
    font-size: 13px;
    gap: 7px;
  }
  .metric-value {
    gap: 4px;
  }
  .metric-value small {
    font-size: 12px;
  }
  .metric-icon {
    width: 27px;
    height: 27px;
    border-radius: 8px;
    font-size: 16px;
  }
  .reserve :deep(.el-card__body) {
    grid-template-columns: 1fr;
    gap: 0;
  }
  .family + .family {
    border-top: 1px solid var(--line);
  }
  .service-data {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .gauge {
    width: 84px;
  }
  .uptime {
    font-size: 12px;
  }
}
@media (max-width: 390px) {
  .metrics a {
    padding: 12px;
  }
  .metric-arrow {
    display: none;
  }
}
</style>
