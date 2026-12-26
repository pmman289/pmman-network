import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { after, beforeEach, test } from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { createServer } from 'vite';
import { createPinia, setActivePinia } from 'pinia';
import axios from 'axios';

const session = new Map();
Object.defineProperty(globalThis, 'sessionStorage', {
  configurable: true,
  value: {
    getItem: (key) => session.get(key) ?? null,
    setItem: (key, value) => session.set(key, value),
    removeItem: (key) => session.delete(key),
  },
});
const bus = new EventTarget();
Object.assign(bus, { clearTimeout, setTimeout: (...args) => setTimeout(...args).unref() });
let adapter;
axios.defaults.adapter = (config) => adapter(config);
const runtime = await createServer({
  configFile: false,
  logLevel: 'silent',
  appType: 'custom',
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
});
const sessionModule = await runtime.ssrLoadModule('/src/auth/session.ts');
const { useAuthStore } = await runtime.ssrLoadModule('/src/stores/auth.ts');
const { useAdminStore } = await runtime.ssrLoadModule('/src/stores/admin.ts');
const { api } = await runtime.ssrLoadModule('/src/api/admin.ts');
const { addressPoolsApi } = await runtime.ssrLoadModule('/src/api/addressPools.ts');
const { invitationApi } = await runtime.ssrLoadModule('/src/api/invitations.ts');
globalThis.window = bus;
const principal = () => ({
  role: 'admin',
  username: 'operator',
  user_id: randomUUID(),
  token: randomUUID(),
  expires_at: new Date(Date.now() + 100000).toISOString(),
  must_change_password: false,
});
after(async () => {
  delete globalThis.window;
  delete globalThis.sessionStorage;
  await runtime.close();
});
beforeEach(() => {
  setActivePinia(createPinia());
  session.clear();
  sessionModule.saveSession(principal());
  adapter = () => assert.fail('unexpected API request');
});
const response = (data) => ({ data, status: 200 });
const failure = (status, data) =>
  Object.assign(new Error('raw transport error'), {
    isAxiosError: true,
    response: { status, data },
  });
test('malformed storage is discarded and unavailable storage never falls back to local storage', () => {
  session.set('pmman-admin-session-v1', '{');
  assert.equal(sessionModule.readSession(), null);
  assert.equal(session.size, 0);
});
test('an older refresh cannot replace a newer snapshot or its status', async () => {
  const store = useAdminStore();
  let value = 'initial';
  const pending = [];
  store.attach(() => new Promise((resolve) => pending.push(resolve)));
  const refresh = store.refresh();
  pending[1](() => {
    value = 'new';
  });
  await refresh;
  pending[0](() => {
    value = 'old';
  });
  await setImmediate();
  assert.equal(value, 'new');
  assert.equal(store.loading, false);
  assert.ok(store.updatedAt);
});
test('a failed refresh preserves the last successful data and timestamp', async () => {
  const store = useAdminStore();
  let value = 0;
  store.attach(async () => {
    if (value) throw new Error('temporarily unavailable');
    return () => {
      value = 1;
    };
  });
  await setImmediate();
  const time = store.updatedAt;
  await store.refresh();
  assert.equal(value, 1);
  assert.equal(store.updatedAt, time);
  assert.equal(store.error, 'temporarily unavailable');
});
test('a detached page and a replaced identity cannot publish their pending snapshot', async () => {
  const store = useAdminStore();
  let pending;
  const detach = store.attach(
    () =>
      new Promise((resolve) => {
        pending = resolve;
      }),
  );
  let published = false;
  detach();
  pending(() => {
    published = true;
  });
  await setImmediate();
  store.attach(
    () =>
      new Promise((resolve) => {
        pending = resolve;
      }),
  );
  useAuthStore().session = principal();
  pending(() => {
    published = true;
  });
  await setImmediate();
  assert.equal(published, false);
  assert.equal(store.updatedAt, '');
});
test('the forced password flow dispatches no administrative data reads', async () => {
  const store = useAdminStore();
  useAuthStore().session.must_change_password = true;
  let reads = 0;
  store.attach(async () => {
    reads++;
    return () => {};
  });
  await store.refresh();
  assert.equal(reads, 0);
});
test('a normal user is denied, revoked on the server and never stored', async () => {
  const auth = useAuthStore();
  auth.logout();
  const member = { ...principal(), role: 'user' };
  const urls = [];
  let scoped = false;
  adapter = async (config) => {
    urls.push(config.url);
    if (config.url === '/auth/login') return response(member);
    scoped = config.headers.Authorization === 'Bearer ' + member.token;
    return { status: 204 };
  };
  await assert.rejects(auth.login('member', randomUUID()), /没有管理后台访问权限/);
  assert.deepEqual(urls, ['/auth/login', '/auth/logout']);
  assert.equal(scoped, true);
  assert.equal(auth.authenticated, false);
  assert.equal(session.size, 0);
});
test('401 only expires its own session and a late 200 never crosses identities', async () => {
  const events = [];
  const listener = () => events.push('expired');
  bus.addEventListener('pmman:unauthorized', listener);
  try {
    let release;
    adapter = () =>
      new Promise((resolve, reject) => {
        release = { resolve, reject };
      });
    const old = api.users();
    sessionModule.saveSession(principal());
    release.reject(failure(401));
    await assert.rejects(old, /登录|用户名/);
    assert.equal(events.length, 0);
    const stale = api.users();
    sessionModule.saveSession(principal());
    release.resolve(response([]));
    await assert.rejects(stale, /变更/);
    adapter = async () => {
      throw failure(401);
    };
    await assert.rejects(api.users());
    assert.equal(events.length, 1);
  } finally {
    bus.removeEventListener('pmman:unauthorized', listener);
  }
});
test('HTTP errors preserve safe API details, including diagnostic blobs, without exposing request data', async () => {
  adapter = async () => {
    throw failure(404, new Blob([JSON.stringify({ error: '报告已清理' })]));
  };
  await assert.rejects(api.downloadDiagnostic('user', 'report'), {
    message: '报告已清理',
    status: 404,
  });
  adapter = async () => {
    throw failure(403);
  };
  await assert.rejects(api.users(), { message: '没有权限执行此操作', status: 403 });
});
test('a wrong current password keeps the session, but an ordinary 401 expires it', async () => {
  let count = 0;
  const listener = () => count++;
  bus.addEventListener('pmman:unauthorized', listener);
  try {
    adapter = async () => {
      const cause = failure(401);
      cause.response.headers = { 'x-pmman-password-incorrect': 'true' };
      throw cause;
    };
    await assert.rejects(api.changePassword(randomUUID(), randomUUID()), /当前密码不正确/);
    assert.equal(count, 0);
    await assert.rejects(api.users());
    assert.equal(count, 1);
    adapter = async () => {
      throw failure(401);
    };
    await assert.rejects(api.changePassword(randomUUID(), randomUUID()));
    assert.equal(count, 2);
  } finally {
    bus.removeEventListener('pmman:unauthorized', listener);
  }
});
test('user operations bind the selected immutable account ID even when a name is reused', async () => {
  const user = { username: 'member.one', user_id: randomUUID() };
  const seen = [];
  adapter = async ({ headers, url, method }) => {
    seen.push([method, url, headers['X-Pmman-Expected-User-Id']]);
    throw failure(409, { error: '账户已变更' });
  };
  for (const call of [
    () => api.deleteUser(user),
    () => api.password(user, randomUUID()),
    () => api.capabilities(user, {}),
    () => api.userStatus(user, false),
    () => api.addressLease(user, {}),
    () => api.portForwardPolicy(user),
    () => api.savePortForwardPolicy(user, {}),
    () => invitationApi.policy(user),
    () => invitationApi.savePolicy(user, {}),
    () => addressPoolsApi.policy(user),
    () => addressPoolsApi.savePolicy(user, {}),
  ])
    await assert.rejects(call(), { status: 409, message: '账户已变更' });
  assert.equal(seen.length, 11);
  assert.deepEqual(seen[0], ['delete', '/admin/users/member.one', user.user_id]);
  assert.ok(
    seen.every(([, url, id]) => url.startsWith('/admin/users/member.one') && id === user.user_id),
  );
  for (const invalid of [
    { ...user, user_id: '' },
    { ...user, username: '..' },
  ])
    await assert.rejects(api.deleteUser(invalid), /标识无效/);
  assert.equal(seen.length, 11);
});
test('multipart uploads allow time for the master body deadline and signature verification', async () => {
  const limits = [];
  adapter = async ({ timeout }) => {
    limits.push(timeout);
    return response({});
  };
  await api.geosite();
  await api.saveGeosite(new FormData());
  await api.createClientRelease('beta', new FormData());
  assert.deepEqual(limits, [15000, 150000, 150000]);
});
test('signed version mutations pin the edited manifest and report concurrent replacements', async () => {
  const row = { channel: 'beta', version: '1.0.0', signature: randomUUID() };
  const seen = [];
  adapter = async ({ headers, url, method }) => {
    seen.push([url, method, headers['If-Match']]);
    throw failure(412);
  };
  await assert.rejects(api.editClientRelease(row, new FormData()), { status: 412 });
  await assert.rejects(api.deleteClientRelease(row), { status: 412 });
  assert.deepEqual(
    seen,
    ['post', 'delete'].map((method) => [
      '/admin/client-releases/beta/1.0.0',
      method,
      '"' + row.signature + '"',
    ]),
  );
});
test('new and existing forward entry changes use opposite HTTP preconditions', async () => {
  const seen = [];
  adapter = async ({ headers, url }) => {
    seen.push([url, headers['If-Match'], headers['If-None-Match']]);
    throw failure(412);
  };
  await assert.rejects(api.savePortForwardEntry({ entry_id: 'a' }), { status: 412 });
  await assert.rejects(api.editPortForwardEntry('a', { entry_id: 'a' }), { status: 412 });
  assert.deepEqual(seen, [
    ['/admin/port-forward/entries', undefined, '*'],
    ['/admin/port-forward/entries/a', '*', undefined],
  ]);
});
test('local logout completes before a failed remote revocation and cannot log out a newer user', async () => {
  const auth = useAuthStore();
  let reject;
  adapter = () =>
    new Promise((_resolve, fail) => {
      reject = fail;
    });
  const logout = auth.logoutRemote();
  assert.equal(auth.authenticated, false);
  assert.equal(session.size, 0);
  adapter = async () => response(principal());
  await auth.login('operator', randomUUID());
  reject(failure(503));
  await logout;
  assert.equal(auth.authenticated, true);
  assert.equal(auth.notice, '');
});

test('a device confirmation is bound to its public key and configuration generation', async () => {
  const device = {
    device_id: randomUUID(),
    config_version: 43,
    public_key: 'synthetic-public-key',
  };
  adapter = async (config) => {
    assert.equal(config.method, 'post');
    assert.equal(config.url, '/admin/devices/' + device.device_id + '/revoke');
    assert.equal(
      config.headers.get('X-Pmman-Expected-Device-Generation'),
      '43:synthetic-public-key',
    );
    return { data: '', status: 204, headers: {}, config };
  };
  await api.revoke(device);
});
