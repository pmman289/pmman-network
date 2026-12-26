import type { Device, Node } from '../types';
export function nodeState(node: Node) {
  return !node.registered
    ? 'pending'
    : !node.enabled
      ? 'disabled'
      : node.healthy
        ? 'online'
        : 'offline';
}
export function nodeLabel(node: Node) {
  return {
    pending: '待接入',
    disabled: '已停用',
    online: node.connectable ? '在线' : '仅转发入口',
    offline: '离线',
  }[nodeState(node)];
}
export function nodeTone(node: Node) {
  const state = nodeState(node);
  return state === 'online'
    ? 'success'
    : state === 'offline'
      ? 'danger'
      : state === 'pending'
        ? 'warning'
        : 'info';
}
export function deviceLabel(status: Device['status']) {
  return { active: '连接中', revoked: '已撤销', released: '已释放' }[status] ?? '未知状态';
}
export function lastActive(devices: Device[], limit = 5) {
  const recorded = (device: Device) => Math.max(0, Date.parse(device.last_seen_at) || 0);
  return [...devices].sort((a, b) => recorded(b) - recorded(a)).slice(0, limit);
}
export function duration(seconds: number) {
  const minutes = Math.floor(seconds / 60);
  if (minutes < 1) return `${Math.max(0, Math.floor(seconds))} 秒`;
  const hours = Math.floor(minutes / 60);
  if (hours < 1) return `${minutes} 分钟`;
  if (hours < 24) return `${hours} 小时 ${minutes % 60} 分钟`;
  return `${Math.floor(hours / 24)} 天 ${hours % 24} 小时`;
}
