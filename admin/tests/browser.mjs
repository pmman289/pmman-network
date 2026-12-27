// Live, opt-in browser acceptance. Requires a private disposable master and
// temporary PostgreSQL database. Do not point a local proxy at a public master.
import { chromium } from 'playwright-core';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { test } from 'node:test';

const target = new URL(process.env.PMMAN_ADMIN_TEST_URL ?? 'http://127.0.0.1:18339');
const password = process.env.PMMAN_ADMIN_TEST_PASSWORD;
delete process.env.PMMAN_ADMIN_TEST_PASSWORD;
const owner = process.env.PMMAN_ADMIN_TEST_USERNAME ?? 'admin';
const sessionKey = 'pmman-admin-session-v1';
const endpoint = (route) => target.origin + '/admin/#/' + route;
const button = (scope, name) => scope.getByRole('button', { name, exact: true });
const input = (scope, name) =>
  scope
    .locator('.el-form-item')
    .filter({ hasText: name })
    .locator('input:not([type="hidden"]),textarea')
    .first();
const tableRow = (page, name) => page.locator('.el-table__row').filter({ hasText: name }).first();
const hidden = (locator) => locator.waitFor({ state: 'hidden' });
const dialog = (page, name) => page.getByRole('dialog', { name, exact: true });
const confirm = (page, name = '确认') => button(page.locator('.el-message-box'), name).click();
async function action(page, url, click, method = 'POST') {
  const [response] = await Promise.all([
    page.waitForResponse(
      (r) => new URL(r.url()).pathname === '/v1/' + url && r.request().method() === method,
    ),
    click(),
  ]);
  assert.ok(response.ok(), 'unexpected HTTP status ' + response.status());
  return response;
}
async function login(page, username, secret) {
  await page.goto(endpoint('login'));
  await page.locator('input[autocomplete=username]').fill(username);
  await page.locator('input[autocomplete=current-password]').fill(secret);
  return action(page, 'auth/login', () => button(page, '登录控制台').click());
}
async function navigate(page, path, heading) {
  await page.goto(endpoint(path));
  await page.getByRole('heading', { name: heading, exact: true }).waitFor();
  await page.locator('.last-update').filter({ hasText: '更新于' }).waitFor({ state: 'attached' });
}
async function more(page, name, label) {
  await button(tableRow(page, name), '更多操作 · ' + name).click();
  await page.locator('.el-dropdown-menu:visible').getByText(label, { exact: true }).click();
}
async function dismiss(page, scope, name = '取消') {
  await button(scope, name).click();
  await hidden(scope);
}
async function privateContext(browser) {
  const context = await browser.newContext({
    viewport: { width: 1440, height: 960 },
    locale: 'zh-CN',
    reducedMotion: 'reduce',
    acceptDownloads: false,
  });
  context.setDefaultTimeout(8000);
  await context.route('**/*', (route) =>
    new URL(route.request().url()).origin === target.origin ? route.continue() : route.abort(),
  );
  return context;
}

test('isolated master and real browser workflows', { timeout: 190000 }, async (t) => {
  assert.ok(
    ['localhost', '127.0.0.1', '[::1]'].includes(target.hostname) &&
      !target.username &&
      !target.password,
  );
  assert.ok(
    process.env.PMMAN_ADMIN_TEST_ISOLATED === '1' && password,
    'explicit isolated master and temporary administrator password required',
  );
  const browser = await chromium.launch({
    channel: process.env.PMMAN_BROWSER_CHANNEL ?? 'chrome',
    headless: true,
  });
  const id = randomUUID().slice(0, 8);
  const user = 'QA-web-' + id;
  const member = 'QA-invite-' + id;
  const node = 'qa-web-' + id;
  const pool = 'QA-pool-' + id;
  const secret = randomUUID();
  let step = 'admin login';
  let failed = false;
  const context = await privateContext(browser);
  const page = await context.newPage();
  let errors = 0;
  page.on('pageerror', () => errors++);
  let token;
  let invitationId;
  let redeemed = false;
  const ownedUsers = new Set();
  let nodeCreated = false;
  let poolCreated = false;
  async function request(method, path) {
    return context.request.fetch(target.origin + '/v1/admin/' + path, {
      method,
      headers: { Authorization: 'Bearer ' + token },
      maxRedirects: 0,
    });
  }
  async function cleanPool() {
    const response = await request('GET', 'address-pools');
    const pools = await response.json();
    const item = pools.pools.find((p) => p.name === pool);
    if (item)
      assert.ok(
        (
          await request(
            'DELETE',
            'address-pools/' + encodeURIComponent(item.pool_id) + '?revision=' + pools.revision,
          )
        ).ok(),
      );
  }
  try {
    token = (await (await login(page, owner, password)).json()).token;
    await page.waitForURL('**/#/overview');
    await page.getByRole('heading', { name: '主控运行指标' }).waitFor();
    await page.getByText(/正常 · v/).waitFor();
    const auth = () => page.evaluate((key) => !!sessionStorage.getItem(key), sessionKey);
    assert.ok(await auth());
    await page.reload();
    await page.getByRole('heading', { name: '运行概览' }).waitFor();
    t.diagnostic('administrator session restoration and real master metrics passed');

    step = 'new user and duplicate handling';
    await navigate(page, 'users', '用户管理');
    const modal = dialog(page, '新建用户');
    await button(page, '新建用户').click();
    await button(modal, '创建用户').click();
    await modal.getByText('请输入用户名', { exact: true }).waitFor();
    await input(modal, '用户名').fill(user);
    await input(modal, '初始密码').fill(secret);
    await action(page, 'admin/users', () => button(modal, '创建用户').click());
    ownedUsers.add(user);
    await hidden(modal);
    await tableRow(page, user).waitFor();
    await button(page, '新建用户').click();
    await input(modal, '用户名').fill(user);
    await input(modal, '初始密码').fill(secret);
    const [duplicate] = await Promise.all([
      page.waitForResponse(
        (r) => r.request().method() === 'POST' && r.url().endsWith('/admin/users'),
      ),
      button(modal, '创建用户').click(),
    ]);
    assert.equal(duplicate.status(), 409);
    assert.ok(await modal.isVisible());
    await dismiss(page, modal);
    step = 'ordinary member denial and server revocation';
    const ordinary = await privateContext(browser);
    const publicPage = await ordinary.newPage();
    const logoutResponse = publicPage.waitForResponse((r) => r.url().endsWith('/auth/logout'));
    await login(publicPage, user, secret);
    assert.ok((await logoutResponse).ok());
    await publicPage.getByText('此账户没有管理后台访问权限').waitFor();
    assert.ok(await publicPage.evaluate((key) => !sessionStorage.getItem(key), sessionKey));
    await ordinary.close();
    t.diagnostic('new user, duplicate conflict and normal-user rejection passed');

    step = 'network capabilities';
    await button(tableRow(page, user), '授权').click();
    const grants = dialog(page, '能力授权 · ' + user);
    await grants.getByText('IPv4 分流', { exact: true }).click();
    await button(grants, '保存授权').click();
    await action(page, 'admin/users/' + user + '/capabilities', () => confirm(page));
    await hidden(grants);
    await tableRow(page, user).getByText('IPv4 分流', { exact: true }).waitFor();

    step = 'dual-stack address picker';
    await more(page, user, '地址租约');
    const addresses = dialog(page, '地址分配 · ' + user);
    await addresses.locator('.el-tab-pane:visible').getByText('池内固定').click();
    const addressSelect = addresses.locator('.el-tab-pane:visible .el-select').last();
    await addressSelect.click();
    await page.locator('.el-select-dropdown__item:visible').first().click();
    await button(addresses, '保存').click();
    await action(page, 'admin/users/' + user + '/address-policy', () => confirm(page));
    await hidden(addresses);
    await tableRow(page, user)
      .getByText(/池内固定/)
      .first()
      .waitFor();
    step = 'invitation authorization';
    await more(page, user, '邀请授权');
    const invitation = dialog(page, user + ' · 邀请授权');
    await invitation.locator('.el-switch').first().click();
    await button(invitation, '保存').click();
    await action(page, 'admin/users/' + user + '/invitation-policy', () => confirm(page));
    await hidden(invitation);

    step = 'forwarding policy';
    await navigate(page, 'port-forward-policies', '端口转发授权');
    await button(tableRow(page, user), '配置').click();
    const policy = dialog(page, '转发授权 · ' + user);
    await policy.getByText('仅允许指定端口').click();
    await policy.getByLabel('目标端口列表').fill('70000');
    await button(policy, '保存策略').click();
    await policy.getByText(/1 至 65535/).waitFor();
    await policy.getByLabel('目标端口列表').fill('80,443');
    await button(policy, '保存策略').click();
    await action(page, 'admin/users/' + user + '/port-forward-policy', () => confirm(page));
    await hidden(policy);
    await tableRow(page, user)
      .getByText(/2 个目标端口/)
      .waitFor();
    t.diagnostic('capability, address, invitation and port-forward authorizations passed');

    step = 'address pool creation and deletion';
    await navigate(page, 'address-pools', '地址池');
    await button(page, '新增地址池').click();
    const poolDialog = dialog(page, '新增地址池');
    await input(poolDialog, '名称').fill(pool);
    await input(poolDialog, '地址段').fill(
      '198.51.100.21/32\n2001:db8:' + id.slice(0, 4) + '::1/128',
    );
    await button(poolDialog, '保存').click();
    const pools = await (await action(page, 'admin/address-pools', () => confirm(page))).json();
    poolCreated = true;
    const poolId = pools.pools.find((row) => row.name === pool).pool_id;
    await button(tableRow(page, pool), '删除').click();
    await action(page, 'admin/address-pools/' + poolId, () => confirm(page, '删除'), 'DELETE');
    poolCreated = false;
    await hidden(tableRow(page, pool));

    step = 'pending node enrollment';
    await navigate(page, 'nodes', '节点管理');
    await button(page, '接入节点').click();
    const enrollment = dialog(page, '接入节点');
    await input(enrollment, '节点 ID').fill(node);
    await input(enrollment, '节点名称').fill(node);
    await input(enrollment, '返回路由表').fill('0xfe');
    await input(enrollment, 'WireGuard 公网接入地址').fill('vpn.example.test:51820');
    await input(enrollment, 'UDP 探测公网地址').fill('probe.example.test:51840');
    await button(enrollment, '创建接入配置').click();
    await enrollment.getByText(/禁止系统保留表/).waitFor();
    await input(enrollment, '返回路由表').fill('51835');
    await enrollment.getByRole('tab', { name: '网络与 DNS' }).click();
    await input(enrollment, 'IPv4 网关地址').fill('192.0.2.1/24');
    await input(enrollment, 'IPv6 网关地址').fill('2001:db8:' + id.slice(4) + '::1/64');
    step = 'DNS resource dependency and retained draft';
    await input(enrollment, 'DNS 监听地址').fill('192.0.2.1');
    await enrollment.getByText(/Windows 客户端仍需主控发布 Geosite/).waitFor();
    await button(enrollment, '管理域名规则').click();
    const geosite = dialog(page, 'Geosite 资源');
    await geosite.getByText('全局域名规则').waitFor();
    await dismiss(page, geosite, '关闭');
    assert.equal(await input(enrollment, 'DNS 监听地址').inputValue(), '192.0.2.1');
    await action(page, 'admin/nodes', () => button(enrollment, '创建接入配置').click());
    nodeCreated = true;
    await enrollment.getByText('专属凭据仅展示一次').waitFor();
    await dismiss(page, enrollment, '关闭');
    await button(tableRow(page, node), '配置').click();
    step = 'pending node route-table update';
    const editor = dialog(page, '节点配置 · ' + node);
    await input(editor, '返回路由表').fill('51836');
    await button(editor, '保存配置').click();
    await action(page, 'admin/nodes/' + node, () => confirm(page));
    await hidden(editor);
    await tableRow(page, node).getByText('51836').waitFor();

    step = 'ICMP access entry and BIRD template';
    await button(tableRow(page, node), '配置').click();
    await editor.getByRole('tab', { name: '网络与 DNS' }).click();
    await editor.getByText(/Windows 客户端仍需主控发布 Geosite/).waitFor();
    await editor.getByRole('tab', { name: '接入入口' }).click();
    await button(editor, '新增入口').click();
    const access = dialog(page, '新增接入入口');
    await input(access, '入口名称').fill('QA-ICMP');
    await input(access, 'WireGuard 公网地址').fill('wireguard.example.test:51820');
    await input(access, '探测目标地址').fill('ping.example.test:51841');
    await access.locator('.el-select').click();
    await page.getByRole('option', { name: 'ICMP Echo' }).click();
    await action(page, 'admin/nodes/' + node + '/entries', () =>
      button(access, '保存入口').click(),
    );
    await hidden(access);
    await editor.getByText(/ICMP · ping/).waitFor();
    await editor.getByRole('tab', { name: '路由广播' }).click();
    await editor.getByText('pmman_network.conf', { exact: true }).first().waitFor();
    await dismiss(page, editor, '关闭');
    await button(tableRow(page, node), '取消接入').click();
    await action(page, 'admin/nodes/' + node + '/cancel', () => confirm(page));
    nodeCreated = false;
    await hidden(tableRow(page, node));
    t.diagnostic(
      'isolated address pool, pending node, routing, ICMP access and cancellation passed',
    );

    step = 'one-time invitation and independent registration';
    await navigate(page, 'invitations', '邀请码');
    await button(page, '创建邀请码').click();
    const invite = dialog(page, '创建邀请码');
    await input(invite, '备注').fill('browser acceptance ' + id);
    const result = await (
      await action(page, 'admin/invitations', () => button(invite, '保存').click())
    ).json();
    invitationId = result.invitation.id;
    const created = dialog(page, '邀请码已创建');
    await created.waitFor();
    const registrationPath = await input(created, '注册链接').inputValue();
    assert.equal(new URL(registrationPath).origin, target.origin);
    await dismiss(page, created, '关闭');
    const registration = await context.newPage();
    await registration.goto(registrationPath);
    await registration.getByRole('heading', { name: '使用邀请码注册' }).waitFor();
    assert.ok(!new URL(registration.url()).hash);
    await registration.locator('input[autocomplete=username]').fill(member);
    for (const field of await registration.locator('input[autocomplete=new-password]').all())
      await field.fill(secret);
    const submission = await action(registration, 'auth/register', () =>
      button(registration, '注册').click(),
    );
    ownedUsers.add(member);
    redeemed = true;
    assert.equal(submission.status(), 201);
    assert.ok(!submission.request().headers()['authorization']);
    await registration.getByText('注册成功').waitFor();
    await registration.close();
    await navigate(page, 'invitation-registrations', '邀请记录');
    await page.getByLabel('注册用户', { exact: true }).fill(member);
    await button(page, '查询').click();
    await tableRow(page, member).waitFor();
    t.diagnostic(
      'creation, private invitation handoff, unauthenticated public registration and history passed',
    );

    step = 'case-sensitive user deletion';
    await navigate(page, 'users', '用户管理');
    for (const username of [user, member]) {
      await more(page, username, '删除账号');
      const deletion = dialog(page, '删除账号 · ' + username);
      const confirmInput = deletion.locator('input');
      await confirmInput.fill(username.toLowerCase());
      assert.ok(await button(deletion, '确认删除账号').isDisabled());
      await confirmInput.fill(username);
      const response = await action(
        page,
        'admin/users/' + username,
        () => button(deletion, '确认删除账号').click(),
        'DELETE',
      );
      assert.equal(response.status(), 204);
      ownedUsers.delete(username);
      await hidden(deletion);
      await hidden(tableRow(page, username));
    }
    step = 'logout';
    await page.getByRole('button', { name: /账户菜单/ }).click();
    await action(page, 'auth/logout', () => page.getByText('退出登录', { exact: true }).click());
    await page.waitForURL('**/#/login');
    assert.ok(!(await auth()));
    assert.equal(errors, 0);
    t.diagnostic('case-sensitive removal, final refresh and logout passed');
  } catch (error) {
    failed = true;
    // Browser errors may contain form values. Keep only the stage and source line.
    const line = error.stack?.match(/browser\.mjs:(\d+)/)?.[1] ?? 'unknown';
    t.diagnostic(step + ' (' + error.name + ', line ' + line + ')');
  } finally {
    if (token) {
      try {
        if (nodeCreated) assert.ok((await request('POST', 'nodes/' + node + '/cancel')).ok());
        if (poolCreated) await cleanPool();
        if (invitationId && !redeemed)
          assert.ok((await request('POST', 'invitations/' + invitationId + '/revoke')).ok());
        for (const username of ownedUsers)
          assert.ok((await request('DELETE', 'users/' + username)).ok());
      } catch {
        failed = true;
        t.diagnostic('temporary resource cleanup failed');
      }
    }
    await browser.close();
  }
  assert.ok(!failed, 'isolated browser flow failed at ' + step);
});

test(
  'responsive routes, retained data on transport error and server-side revocation',
  { timeout: 125000 },
  async (t) => {
    assert.ok(
      ['localhost', '127.0.0.1', '[::1]'].includes(target.hostname) &&
        !target.username &&
        !target.password,
    );
    assert.ok(
      process.env.PMMAN_ADMIN_TEST_ISOLATED === '1' && password,
      'a temporary isolated administrator is required',
    );
    const browser = await chromium.launch({
      channel: process.env.PMMAN_BROWSER_CHANNEL ?? 'chrome',
      headless: true,
    });
    let step = 'login';
    try {
      const context = await privateContext(browser);
      const page = await context.newPage();
      let errors = 0;
      page.on('pageerror', () => errors++);
      const loginResult = await login(page, owner, password);
      await page.waitForURL('**/#/overview');
      const token = (await loginResult.json()).token;
      const routes = new Map([
        ['overview', '运行概览'],
        ['users', '用户管理'],
        ['devices', '设备与地址'],
        ['address-pools', '地址池'],
        ['nodes', '节点管理'],
        ['settings', '网络配置'],
        ['diagnostics', '客户端日志'],
        ['invitations', '邀请码'],
        ['invitation-registrations', '邀请记录'],
        ['client-releases', '客户端版本'],
        ['port-forward-entries', '公网入口'],
        ['port-forward-policies', '端口转发授权'],
        ['port-forwards', '转发租约'],
      ]);
      const verifyWidth = async () => {
        assert.ok(
          await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        );
        assert.equal(await page.locator('.main-content>.el-alert--error').count(), 0);
      };
      for (const width of [1440, 768, 390, 320]) {
        await page.setViewportSize({ width, height: width === 320 ? 640 : 860 });
        await page.emulateMedia({ colorScheme: width === 390 || width === 768 ? 'dark' : 'light' });
        for (const [path, heading] of routes) {
          step = width + ' ' + path;
          await navigate(page, path, heading);
          await verifyWidth();
        }
        step = 'account ' + width;
        await page.goto(endpoint('account'));
        await page.getByRole('heading', { name: '账号安全' }).waitFor();
        await verifyWidth();
        await page.goto(endpoint('not-found'));
        await page.getByText('404', { exact: true }).waitFor();
        await verifyWidth();
        t.diagnostic('checked 14 authenticated routes plus 404, width ' + width);
      }
      step = 'mobile drawer navigation';
      const menuToggle = button(page, '展开或收起导航');
      await menuToggle.press('Enter');
      const drawer = page.locator('.navigation-drawer');
      await drawer.waitFor();
      assert.equal(await menuToggle.getAttribute('aria-expanded'), 'true');
      await drawer.getByRole('button').first().focus();
      await page.keyboard.press('Tab');
      const focused = () => drawer.locator('[role="menuitem"]:focus').getAttribute('aria-label');
      assert.equal(await focused(), '运行概览');
      await page.keyboard.press('ArrowDown');
      assert.equal(await focused(), '节点管理');
      await page.keyboard.press('Enter');
      await page.waitForURL('**/#/nodes');
      await hidden(drawer);
      assert.equal(await menuToggle.getAttribute('aria-expanded'), 'false');
      await button(page, '展开或收起导航').click();
      await page.locator('.navigation-drawer').getByRole('menuitem', { name: '用户管理' }).click();
      await page.waitForURL('**/#/users');
      await tableRow(page, owner).waitFor();
      const bounds = await tableRow(page, owner).evaluate((row) => {
        const first = row.querySelector('td').getBoundingClientRect();
        const last = row.querySelector('td:last-child').getBoundingClientRect();
        return { left: first.left, right: last.left };
      });
      assert.ok(bounds.right - bounds.left > 78);
      const identity = tableRow(page, owner).locator('.user-identity');
      assert.ok((await identity.innerText()).includes('管理员'));
      assert.ok(await identity.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await page.getByRole('combobox', { name: '每页显示条数' }).waitFor();
      await tableRow(page, owner).locator('.el-table__expand-icon').click();
      await page.locator('.user-summary').getByText('创建时间', { exact: false }).waitFor();
      await tableRow(page, owner).locator('.el-table__expand-icon').click();
      await button(page, '新建用户').click();
      const create = dialog(page, '新建用户');
      await create.waitFor();
      assert.ok(
        await create.evaluate((element) => {
          const rect = element.getBoundingClientRect();
          return (
            rect.left >= 0 &&
            rect.right <= innerWidth &&
            rect.top >= 0 &&
            rect.bottom <= innerHeight
          );
        }),
      );
      await dismiss(page, create);
      step = 'empty search and retry';
      const search = page.getByLabel('搜索用户名', { exact: true });
      await search.fill('no-match-' + randomUUID());
      await page.getByText('暂无符合条件的用户').waitFor();
      await search.clear();
      await tableRow(page, owner).waitFor();
      // Explicitly inject one transport failure, then retry against the real master.
      await page.route(
        '**/v1/admin/users',
        (route) => route.fulfill({ status: 503, json: { error: 'temporary test outage' } }),
        { times: 1 },
      );
      const refresh = button(page, '刷新当前页面');
      await refresh.click();
      const error = page.getByText('temporary test outage');
      await error.waitFor();
      assert.ok(await tableRow(page, owner).isVisible());
      await refresh.click();
      await hidden(error);
      t.diagnostic('narrow menu, actions, empty search and injected 503 recovery passed');
      step = 'server-side logout forces 401 redirect';
      // An expired session must immediately discard the current view even
      // when a rolling upgrade has removed the old lazy-loaded modules.
      await page.route('**/LoginView-*.js', (route) => route.abort());
      await button(page, '新建用户').click();
      await dialog(page, '新建用户').waitFor();
      const invalidated = await context.request.post(target.origin + '/v1/auth/logout', {
        headers: { Authorization: 'Bearer ' + token },
        maxRedirects: 0,
      });
      assert.ok(invalidated.ok());
      // Trigger the underlying toolbar action behind the open dialog.
      await refresh.evaluate((el) => el.click());
      await page.waitForURL('**/#/login');
      await page.getByText('登录已失效，请重新登录').waitFor();
      await hidden(dialog(page, '新建用户'));
      assert.equal(await page.locator('.el-table__row').count(), 0);
      assert.ok(await page.evaluate((key) => sessionStorage.getItem(key) === null, sessionKey));
      assert.equal(errors, 0);
      t.diagnostic('real administrator-session revocation cleared the console');
    } catch (error) {
      const line = error.stack?.match(/browser\.mjs:(\d+)/)?.[1] ?? 'unknown';
      assert.fail(step + ' (' + error.name + ', line ' + line + ')');
    } finally {
      await browser.close();
    }
  },
);

// Optional local Windows delivery check. Read canonical installer bytes in a
// browser file input, but never execute them or sign/publish a release.
if (process.env.PMMAN_VERIFY_WINDOWS_PACKAGES === '1') {
  test(
    'the release form distinguishes same-version Windows setup and update packages',
    { timeout: 60000 },
    async () => {
      assert.ok(
        target.hostname === '127.0.0.1' &&
          !target.username &&
          !target.password &&
          process.env.PMMAN_ADMIN_TEST_ISOLATED === '1' &&
          password,
      );
      const { readFile } = await import('node:fs/promises');
      const { version: configured } = JSON.parse(
        await readFile(new URL('../../package.json', import.meta.url), 'utf8'),
      );
      const version = process.env.PMMAN_CLIENT_VERSION || configured;
      assert.match(version, /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/);
      const setupName = 'Pmman Network_' + version + '_no-webview2_x64-setup.exe';
      const updateName = 'Pmman-Network-' + version + '-x64-update.exe';
      const setup = await readFile(
        new URL('../../artifacts/windows-installer/' + setupName, import.meta.url),
      );
      const update = await readFile(
        new URL('../../artifacts/client-updates/' + updateName, import.meta.url),
      );
      const browser = await chromium.launch({
        channel: process.env.PMMAN_BROWSER_CHANNEL ?? 'chrome',
        headless: true,
      });
      const context = await privateContext(browser);
      const page = await context.newPage();
      let posted = false;
      let stage = 'sign in';
      await page.route('**/v1/admin/client-releases/**', (route) => {
        if (route.request().method() === 'GET') return route.fallback();
        posted = true;
        return route.abort();
      });
      try {
        await login(page, owner, password);
        await page.waitForURL('**/#/overview');
        await navigate(page, 'client-releases', '客户端版本');
        const editor = dialog(page, '创建客户端版本');
        const submit = button(editor, '保存并签名');
        async function choose(name, buffer, text) {
          await button(page, '创建版本').click();
          await editor.getByPlaceholder('0.3.0').fill(text);
          await editor
            .locator('input[type="file"]')
            .setInputFiles({ name, mimeType: 'application/octet-stream', buffer });
          await editor.locator('.el-upload-list__item').first().waitFor();
          await hidden(editor.getByText('正在检查安装包类型和版本…'));
        }
        stage = 'reject standard initial installer';
        await choose(setupName, setup, version);
        await editor.getByText(/不超过 64 MiB 的轻量更新包/).waitFor();
        assert.ok(await submit.isDisabled());
        await dismiss(page, editor);
        stage = 'reject renamed setup by its embedded role';
        await choose(updateName, setup, version);
        await editor.getByText(/带有更新标记的轻量更新包/).waitFor();
        assert.ok(await submit.isDisabled());
        await dismiss(page, editor);
        stage = 'check package version before signing';
        await choose(updateName, update, '123.456.789');
        await editor.getByText('更新包版本与发布版本不一致').waitFor();
        assert.ok(await submit.isDisabled());
        await editor.getByPlaceholder('0.3.0').fill(version);
        await submit.click();
        await page
          .locator('.el-message-box')
          .getByText(/确认签名并发布/)
          .waitFor();
        await button(page.locator('.el-message-box'), '取消').click();
        await dismiss(page, editor);
        assert.ok(!posted);
        stage = 'logout';
        await page.getByRole('button', { name: /账户菜单/ }).click();
        await action(page, 'auth/logout', () =>
          page.getByText('退出登录', { exact: true }).click(),
        );
      } catch (error) {
        const line = error.stack?.match(/browser\.mjs:(\d+)/)?.[1] ?? 'unknown';
        // Raw browser errors can contain a form value or a credential.
        assert.fail(stage + ' (' + error.name + ', line ' + line + ')');
      } finally {
        await context.close();
        await browser.close();
      }
    },
  );
}
