import axios from 'axios';
import { readSession } from '../auth/session';

const client = axios.create({ baseURL: '/v1', timeout: 15_000 });
const defaults: Record<number, string> = {
  400: '请求参数无效，请检查表单内容',
  401: '用户名或密码错误，或会话已到期',
  403: '没有权限执行此操作',
  404: '目标记录不存在，请刷新后重试',
  409: '数据冲突，请刷新后检查当前配置',
  413: '上传内容超过大小限制',
  422: '提交的数据格式不正确',
  429: '操作过于频繁，请稍后重试',
  502: '节点服务暂时不可用',
  503: '服务暂时不可用，请稍后重试',
};

async function errorDetail(body: unknown) {
  if (body instanceof Blob && body.size < 64 * 1024) {
    try {
      body = JSON.parse(await body.text());
    } catch {
      return;
    }
  }
  if (body && typeof body === 'object' && 'error' in body && typeof body.error === 'string') {
    return body.error;
  }
}

export class RequestError extends Error {
  status?: number;
  constructor(message: string, status?: number) {
    super(message);
    this.status = status;
  }
}

function expireSession() {
  window.dispatchEvent(new Event('pmman:unauthorized'));
}

// Capture identity before dispatch. Neither a late success nor an old 401 may
// update another session. Login and best-effort revocation are self-contained.
async function request<T>(
  method: 'get' | 'post' | 'delete',
  url: string,
  data?: unknown,
  blob = false,
  revokeToken?: string,
): Promise<T> {
  const scoped = url !== '/auth/login' && url !== '/auth/logout';
  const token = scoped ? readSession()?.token : revokeToken;
  if (scoped && !token) {
    expireSession();
    throw new RequestError('请重新登录', 401);
  }
  try {
    const response = await client.request<T>({
      method,
      url,
      data,
      responseType: blob ? 'blob' : 'json',
      headers: token ? { Authorization: `Bearer ${token}` } : undefined,
    });
    if (scoped && readSession()?.token !== token) throw new RequestError('登录状态已变更');
    if (
      !blob &&
      response.status !== 204 &&
      typeof response.data === 'string' &&
      response.data.trim()
    ) {
      throw new RequestError('服务响应格式无效，请检查主控地址');
    }
    return response.data;
  } catch (error) {
    if (error instanceof RequestError) throw error;
    if (!axios.isAxiosError(error)) throw new RequestError('请求失败，请重新尝试');
    const status = error.response?.status;
    if (status === 401 && scoped && token === readSession()?.token) expireSession();
    const detail = await errorDetail(error.response?.data);
    const fallback = status
      ? (defaults[status] ?? `服务请求失败（${status}）`)
      : error.code === 'ECONNABORTED'
        ? '请求超时，请先刷新并核对结果'
        : '无法访问主控，请检查网络连接';
    throw new RequestError(detail || fallback, status);
  }
}
export const get = <T>(url: string) => request<T>('get', url);
export const getBlob = (url: string) => request<Blob>('get', url, undefined, true);
export const post = <T = void>(url: string, data?: unknown) => request<T>('post', url, data);
export const remove = <T = void>(url: string) => request<T>('delete', url);
export const endSession = (token: string) =>
  request<void>('post', '/auth/logout', undefined, false, token);
