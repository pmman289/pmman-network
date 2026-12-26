import type { Session } from '../types';

const key = 'pmman-admin-session-v1';

export function validSession(value: unknown): value is Session {
  if (!value || typeof value !== 'object') return false;
  const session = value as Partial<Session>;
  return (
    session.role === 'admin' &&
    typeof session.token === 'string' &&
    /^\S+$/.test(session.token) &&
    typeof session.user_id === 'string' &&
    !!session.user_id &&
    typeof session.username === 'string' &&
    !!session.username &&
    typeof session.must_change_password === 'boolean' &&
    typeof session.expires_at === 'string' &&
    Date.parse(session.expires_at) > Date.now()
  );
}

export function readSession(): Session | null {
  try {
    const value: unknown = JSON.parse(sessionStorage.getItem(key) ?? 'null');
    if (validSession(value)) return value;
  } catch {
    // Invalid JSON or unavailable session storage. Never fall back to local storage.
  }
  saveSession(null);
  return null;
}

export function saveSession(session: Session | null) {
  try {
    if (session) sessionStorage.setItem(key, JSON.stringify(session));
    else sessionStorage.removeItem(key);
  } catch {
    if (session) throw new Error('无法写入浏览器会话，请允许本站使用会话存储后重试');
  }
}
