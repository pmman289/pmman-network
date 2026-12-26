import type { PortForwardEntry, PortForwardPolicy, PortForwardRange } from '../types';
import type { InvitationForwardGrant } from '../../../shared/invitations';
import { splitList } from './validation';

export const states: Record<string, string> = {
  pending: '待处理',
  applying: '启用中',
  active: '已启用',
  error: '异常',
  releasing: '释放中',
  released: '已释放',
  expired: '已过期',
};
export function entryIdError(value: string, entries: PortForwardEntry[], editing: boolean) {
  if (!/^(?!\.{1,2}$)[A-Za-z0-9_.-]{1,128}$/.test(value))
    return '入口 ID 限 1 至 128 位字母、数字、点、下划线或短横线';
  if (!editing && entries.some((entry) => entry.entry_id === value))
    return '该入口 ID 已存在，请使用其他 ID 或编辑原入口';
  return '';
}
export function socketAddress(value: string, port: number) {
  return (value.includes(':') && !value.startsWith('[') ? '[' + value + ']' : value) + ':' + port;
}
export function parsePorts(value: string, required = false) {
  const items = splitList(value);
  if (required && !items.length) throw new Error('请至少填写一个端口');
  if (items.some((v) => !/^\d{1,5}$/.test(v) || Number(v) < 1 || Number(v) > 65535))
    throw new Error('端口必须是 1 至 65535 的整数');
  return [...new Set(items.map(Number))].sort((a, b) => a - b);
}
export function parseRanges(value: string): PortForwardRange[] {
  const ranges = splitList(value)
    .map((part) => {
      const match = /^(\d{1,5})(?:-(\d{1,5}))?$/.exec(part);
      if (!match) throw new Error('端口范围格式无效，例如 20000-20999 或 30000');
      const start = Number(match[1]);
      const end = Number(match[2] ?? match[1]);
      if (start < 1 || start > end || end > 65535)
        throw new Error('端口范围必须在 1 至 65535 之间，起始端口不能大于结束端口');
      return { start, end };
    })
    .sort((a, b) => a.start - b.start);
  if (!ranges.length) throw new Error('请填写端口范围');
  if (ranges.some((v, i) => i > 0 && v.start <= ranges[i - 1].end))
    throw new Error('端口范围不能重叠');
  return ranges;
}
export const formatRange = (range: PortForwardRange) =>
  range.start === range.end ? String(range.start) : `${range.start}-${range.end}`;

export function validateForwardPolicy(
  policy: InvitationForwardGrant,
  entries: PortForwardEntry[] | ReadonlyMap<string, PortForwardEntry>,
  invited = false,
) {
  if (
    !Number.isInteger(policy.max_active_forwards) ||
    policy.max_active_forwards < 0 ||
    policy.max_active_forwards > 1024
  )
    return '并发额度应为 0 至 1024 之间的整数';
  if (policy.enabled && invited && !policy.max_active_forwards) return '受邀用户的转发额度应大于 0';
  if (policy.enabled && (!policy.allowed_families.length || !policy.allowed_protocols.length))
    return '请至少选择一个地址族和一种协议';
  if (policy.enabled && policy.max_active_forwards && !policy.allowed_entry_ids.length)
    return '启用转发前请至少选择一个可用入口';
  const byId = Array.isArray(entries)
    ? new Map(entries.map((entry) => [entry.entry_id, entry]))
    : entries;
  for (const id of policy.allowed_entry_ids) {
    const entry = byId.get(id);
    if (!entry) return '策略引用了已删除的入口，请移除失效的选择';
    if (
      policy.enabled &&
      policy.max_active_forwards &&
      (!entry.enabled ||
        !policy.allowed_families.includes(entry.family) ||
        !entry.protocols.some((protocol) => policy.allowed_protocols.includes(protocol)))
    )
      return `请核对入口「${entry.name}」是否启用并符合协议和地址族授权`;
  }
  return '';
}

export function policyStatus(
  policy: PortForwardPolicy | undefined,
  entries: PortForwardEntry[] | ReadonlyMap<string, PortForwardEntry>,
): 'enabled' | 'disabled' | 'incomplete' | 'unknown' {
  if (!policy) return 'unknown';
  if (!policy.enabled || !policy.max_active_forwards) return 'disabled';
  return validateForwardPolicy(policy, entries) ? 'incomplete' : 'enabled';
}
/** Unconfigured masters return empty arrays. Supply a valid editable draft
 * while keeping the forwarding switch off, zero quota and zero entries. */
export function policyDraft(policy: PortForwardPolicy): PortForwardPolicy {
  const draft = structuredClone(policy);
  if (!draft.enabled && draft.max_active_forwards === 0 && !draft.allowed_entry_ids.length) {
    if (!draft.allowed_protocols.length) draft.allowed_protocols = ['tcp'];
    if (!draft.allowed_families.length) draft.allowed_families = ['ipv4', 'ipv6'];
  }
  return draft;
}
