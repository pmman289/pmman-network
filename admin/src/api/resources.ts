import { api } from './admin';
import { addressPoolsApi } from './addressPools';
import { get, RequestError } from './client';
import type { User, PortForwardPolicy, PortForward } from '../types';
export interface Metrics {
  uptime_seconds: number;
  requests_total: number;
  requests_in_flight: number;
  responses_4xx: number;
  responses_5xx: number;
  rate_limited_total: number;
  latency_ms_total: number;
  database_schema_version: number;
  database_healthy: boolean;
}

async function metrics() {
  try {
    return { metrics: await get<Metrics>('/admin/metrics'), metricsError: '' };
  } catch (error) {
    const absent = error instanceof RequestError && error.status === 404;
    return { metrics: null, metricsError: absent ? '' : '主控运行指标暂不可用' };
  }
}

export async function overviewSnapshot() {
  const [users, nodes, devices, pools, status] = await Promise.all([
    api.users(),
    api.nodes(),
    api.devices(),
    addressPoolsApi.list(),
    metrics(),
  ]);
  return { users, nodes, devices, pools, ...status };
}
export async function networkSnapshot() {
  const [pools, settings] = await Promise.all([addressPoolsApi.list(), api.pool()]);
  return { pools, settings };
}
export async function deviceSnapshot() {
  const [nodes, devices] = await Promise.all([api.nodes(), api.devices()]);
  return { nodes, devices };
}

export async function forwardSnapshot(leases: boolean) {
  const [nodes, entries, allocations] = await Promise.all([
    api.nodes(),
    api.portForwardEntries(),
    leases ? api.portForwardAllocations() : [],
  ]);
  return { nodes, entries, allocations };
}

// Older masters expose only one policy per URL. Cap concurrent reads, retain
// immutable identity keys and report any incomplete snapshot to the page.
export async function collectPolicies(users: User[], read = api.portForwardPolicy) {
  const policies = new Map<string, PortForwardPolicy>();
  const missing: User[] = [];
  for (const user of users) {
    if (user.port_forward_policy) policies.set(user.user_id, user.port_forward_policy);
    else missing.push(user);
  }
  let next = 0;
  let failed = false;
  async function worker() {
    while (!failed && next < missing.length) {
      const user = missing[next++];
      try {
        policies.set(user.user_id, await read(user));
      } catch (error) {
        failed = true;
        throw error;
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(missing.length, 4) }, worker));
  return policies;
}

// Mirrors PortForwardStore::active_count, including failed or releasing rules
// until the gateway has confirmed their removal.
export function quotaUsage(allocations: Pick<PortForward, 'user_id' | 'state'>[]) {
  const usage = new Map<string, number>();
  for (const lease of allocations) {
    if (lease.state !== 'released' && lease.state !== 'expired')
      usage.set(lease.user_id, (usage.get(lease.user_id) ?? 0) + 1);
  }
  return usage;
}
export async function policySnapshot() {
  const [users, entries, allocations, devices] = await Promise.all([
    api.users(),
    api.portForwardEntries(),
    api.portForwardAllocations(),
    api.devices(),
  ]);
  const members = users.filter((user) => user.role === 'user');
  const policies = await collectPolicies(members);
  return {
    members,
    policies,
    entries,
    active: quotaUsage(allocations),
    online: devices.filter((device) => device.status === 'active').length,
  };
}
