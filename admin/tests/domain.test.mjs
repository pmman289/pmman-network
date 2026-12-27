import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { after, test } from 'node:test';
import { createServer } from 'vite';

// Load the real TypeScript modules using the application's transformer.
// No HTTP listener, service or external API is used by this unit suite.
const runtime = await createServer({
  configFile: false,
  logLevel: 'silent',
  appType: 'custom',
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
});
after(() => runtime.close());
const source = (name) => runtime.ssrLoadModule('/src/' + name + '.ts');
const form = await source('utils/validation');
const network = await source('utils/nodeNetwork');
const forwarding = await source('utils/forwarding');
const enrollment = await source('utils/enrollment');
const status = await source('utils/status');
const { collectPolicies, quotaUsage } = await source('api/resources');
const { validSession } = await source('auth/session');

test('reserve gauges preserve huge IPv6 counts and distinguish true limits', () => {
  const pool = 2n ** 64n - 2n;
  assert.deepEqual(status.reserveRatio(0n, 0n), { remaining: 0, percentage: '—', low: false });
  assert.equal(status.reserveRatio(pool, pool).percentage, '100%');
  assert.equal(status.reserveRatio(pool - 1n, pool).percentage, '>99.9%');
  assert.equal(status.reserveRatio(1n, pool).percentage, '<0.1%');
  assert.equal(status.reserveRatio(0n, pool).percentage, '0.0%');
  assert.equal(status.reserveRatio(1n, 10n).low, false);
  assert.equal(status.reserveRatio(99n, 1000n).low, true);
  assert.equal(status.reserveRatio(13n, 30n).percentage, '43.3%');
});

test('new names exclude URL dot segments, passwords follow the API byte limit', () => {
  for (const name of ['.', '..', '', 'space name', 'A'.repeat(65)])
    assert.ok(!form.validUsername(name));
  for (const name of ['alpha', 'u.2', 'A'.repeat(64)]) assert.ok(form.validUsername(name));
  assert.equal(form.validPassword('字'.repeat(85)), true);
  assert.equal(form.validPassword('字'.repeat(86)), false);
  assert.equal(form.validPassword('a'.repeat(5)), false);
});

test('address and prefix validation distinguishes families and host routes', () => {
  for (const invalid of ['1.2.3.256', '01.2.3.4', '192.0.2', '1:::4', '::g', 'fe80::%en0', '[::1]'])
    assert.ok(!form.validIP(invalid));
  for (const value of ['2001:db8::1', '::ffff:192.0.2.3', '::']) assert.ok(form.validIP(value, 6));
  for (const invalid of ['::/129', '192.0.2.1/33', '::/', '192.0.2.1/24/32', '192.0.2.1'])
    assert.ok(!form.validCIDR(invalid));
  assert.deepEqual(form.cidrList('192.0.2.1/32，2001:db8::1/128\n192.0.2.1/32'), [
    '192.0.2.1/32',
    '2001:db8::1/128',
  ]);
  assert.throws(() => form.cidrList('2001:db8::/64 invalid'));
});
test('WireGuard and challenge endpoints require distinct valid ports', () => {
  network.checkEndpoints('vpn.example.test:51820', '[2001:db8::1]:51840');
  for (const host of [
    'vpn:0',
    'vpn:65536',
    'name@vpn:123',
    '999.0.0.1:30',
    '0.0.0.0:51820',
    '224.0.0.1:51820',
    '[::]:51820',
    '[ff02::1]:51820',
    '::1:30',
    '[::1]:51840',
  ]) {
    assert.throws(() => network.checkEndpoints(host, 'probe.example.test:51840'));
  }
});
test('gateway defaults require the Geosite notice even when DNS is left blank', () => {
  const draft = network.networkDraft();
  assert.equal(network.needsGeosite(draft), false);
  draft.gateway_ipv6 = 'fd00:12::1/64';
  assert.ok(network.needsGeosite(draft));
  for (const gateway_ipv4 of ['0.0.0.0/16', '224.0.0.1/16', '192.0.2.1/0'])
    assert.throws(() => network.buildNetwork({ ...draft, gateway_ipv4 }));
  for (const gateway_ipv6 of ['0:0::/128', 'ff02::1/128', 'fd00::1/0'])
    assert.throws(() => network.buildNetwork({ ...draft, gateway_ipv6 }));
});
test('gateway edits preserve configured families and allow single-stack migration', () => {
  const empty = network.networkDraft();
  const v4 = { ...empty, gateway_ipv4: '192.0.2.1/24' };
  const v6 = { ...empty, gateway_ipv6: 'fd88::1/64' };
  const dual = { ...v4, gateway_ipv6: v6.gateway_ipv6 };
  const original = network.buildNetwork(dual);
  assert.throws(() => network.buildNetwork(v4, original), /IPv6 网关不能直接清空/);
  assert.throws(() => network.buildNetwork(v6, original), /IPv4 网关不能直接清空/);
  assert.throws(() => network.buildNetwork(empty, network.buildNetwork(v6)), /迁移/);
  assert.throws(
    () => network.buildNetwork({ ...v4, gateway_ipv4: ' ' }, network.buildNetwork(v4)),
    /迁移/,
  );
  assert.deepEqual(network.buildNetwork(dual, network.buildNetwork(v4)), original);
  const moved = network.buildNetwork(
    { ...v6, gateway_ipv6: 'fd88::2/64' },
    network.buildNetwork(v6),
  );
  assert.equal(moved.gateway_ipv4, null);
  assert.equal(moved.gateway_ipv6, 'fd88::2/64');
  assert.ok(network.replacesGateway(network.buildNetwork(v6), moved));
  assert.equal(network.replacesGateway(network.buildNetwork(v4), original), false);
  assert.equal(
    network.replacesGateway(original, {
      ...original,
      gateway_ipv4: '192.0.2.1/32',
      gateway_ipv6: 'fd88:0:0:0:0:0:0:1/96',
      dns_servers: ['192.0.2.53'],
    }),
    false,
  );
});
test('return table validation rejects built-in tables, aliases and non-decimal IDs', () => {
  for (const value of [
    '0',
    '253',
    '254',
    '255',
    '0254',
    '00',
    '0xfe',
    '0XFE',
    'main',
    'local',
    'default',
    'all',
    'unspec',
    '.alias',
    '-id',
    'id/path',
    '4294967296',
  ])
    assert.ok(!network.validRouteTable(value), value);
  for (const value of ['', '51830', 'ospf_return', 'custom.out', '4294967295'])
    assert.ok(network.validRouteTable(value), value);
});
test('network draft keeps client compatibility routes and validates exact DNS rules', () => {
  const original = {
    ipv4_split_routes: ['198.51.100.0/24'],
    ipv6_split_routes: ['2001:db8:10::/64'],
  };
  const draft = network.networkDraft();
  draft.gateway_ipv4 = '192.0.2.1/24';
  draft.pmmandns_rules = '# comment\ndomain:.example.test=1.1.1.1,[2001:db8::1]:53';
  assert.throws(() => network.buildNetwork(draft, original), /全部地址和端口/);
  draft.pmmandns_domestic_upstreams = '223.5.5.5';
  draft.pmmandns_foreign_upstreams = '2001:db8:0::1,1.1.1.1:53';
  const saved = network.buildNetwork(draft, original);
  assert.deepEqual(saved.pmmandns_rules, [
    { suffix: 'example.test', upstreams: ['1.1.1.1', '[2001:db8::1]:53'] },
  ]);
  assert.deepEqual(saved.ipv4_split_routes, original.ipv4_split_routes);
  assert.deepEqual(saved.ipv6_split_routes, original.ipv6_split_routes);
  for (const bad of [
    'bad',
    'x=',
    'ab=not-an-ip',
    'a=b=c',
    'bad..domain=223.5.5.5',
    'partial=1.1.1.1',
    'duplicates=1.1.1.1,1.1.1.1',
    'port=1.1.1.1,[2001:db8::1]:5353',
    'other=192.0.2.53',
  ]) {
    draft.pmmandns_rules = bad;
    assert.throws(() => network.buildNetwork(draft));
  }
});
test('managed DNS rejects gateway loops on every port and verifies both groups', () => {
  const draft = {
    ...network.networkDraft(),
    gateway_ipv4: '192.0.2.1/24',
    gateway_ipv6: 'fd88::1/64',
    dns_servers: 'fd88:0::1',
    pmmandns_domestic_upstreams: '192.0.2.53',
    pmmandns_foreign_upstreams: '198.51.100.53:5353',
  };
  assert.equal(network.buildNetwork(draft).dns_servers[0], 'fd88:0::1');
  for (const upstream of [
    '192.0.2.1',
    '192.0.2.1:5353',
    '[::ffff:192.0.2.1]:853',
    '::ffff:0.0.0.0',
    '::ffff:224.0.0.1',
    '[fd88:0::1]:5353',
    '0.0.0.0',
    '224.0.0.1:5353',
    '[::]:53',
    'ff01::1',
  ]) {
    assert.throws(
      () => network.buildNetwork({ ...draft, pmmandns_domestic_upstreams: upstream }),
      /上游/,
    );
  }
  assert.throws(
    () => network.buildNetwork({ ...draft, pmmandns_foreign_upstreams: '' }),
    /同时配置/,
  );
  assert.throws(() => network.buildNetwork({ ...draft, dns_servers: '192.0.2.54' }), /监听/);
  assert.throws(() => network.buildNetwork({ ...draft, gateway_ipv6: 'fd88::2/64' }), /网关变更/);
  assert.throws(
    () =>
      network.buildNetwork({
        ...draft,
        pmmandns_domestic_rules: 'domain:Example.com',
        pmmandns_rules: 'example.com=192.0.2.53',
      }),
    /重复/,
  );
});
test('legacy and implicit DNS groups work without changing external DNS or filling the draft', () => {
  const draft = { ...network.networkDraft(), gateway_ipv4: '192.0.2.1/24' };
  const external = network.buildNetwork({ ...draft, dns_servers: '198.51.100.53' });
  assert.deepEqual(external.dns_servers, ['198.51.100.53']);
  assert.deepEqual(external.pmmandns_domestic_upstreams, []);
  const defaults = network.buildNetwork({
    ...draft,
    pmmandns_rules: 'global.example=1.1.1.1:53,8.8.8.8',
  });
  assert.deepEqual(defaults.pmmandns_foreign_upstreams, []);
  const legacy = {
    ...draft,
    pmmandns_upstreams: '192.0.2.53',
    pmmandns_foreign_upstreams: '198.51.100.53',
    pmmandns_domestic_rules: 'cn.example',
    pmmandns_rules: 'legacy.example=192.0.2.53:53',
  };
  assert.deepEqual(network.buildNetwork(legacy).pmmandns_domestic_rules, ['cn.example']);
  assert.throws(
    () => network.buildNetwork({ ...legacy, pmmandns_geosite_enabled: true }),
    /Geosite/,
  );
});
test('deployment origins require HTTPS except local development, no credentials or redirects', () => {
  assert.equal(
    enrollment.masterOrigin('https://master.example.test/'),
    'https://master.example.test',
  );
  assert.equal(enrollment.masterOrigin('http://[::1]:18340'), 'http://[::1]:18340');
  for (const value of [
    'http://master.example.test',
    'https://example.test/private',
    'https://name@example.test',
    'https://example.test?x=1',
    'https://example.test:0',
    'https://example.test/../',
  ])
    assert.throws(() => enrollment.masterOrigin(value));
});
test('deployment instructions isolate systemd identity and private state without persisted credentials', () => {
  const fixture = {
    node: {
      nodeId: 'unit-node',
      name: "test ' $ node",
      network: network.buildNetwork(network.networkDraft()),
    },
    node_token: randomUUID(),
  };
  const draft = enrollment.deploymentDefaults('https://master.example.test');
  draft.wireguard_endpoint = 'node.example.test:51820';
  draft.probe_endpoint = 'node.example.test:51841';
  const script = enrollment.deploymentScript(fixture, draft);
  const env = enrollment.environmentFile(fixture, draft);
  assert.ok(env.includes('/var/lib/pmman-network-node-unit-node/wireguard-private.key'));
  assert.ok(env.includes('PMMAN_PORT_FORWARD_SCOPE="node"'));
  assert.ok(env.includes('PMMAN_NODE_BINARY="/opt/pmman-network-node-unit-node/pmman-node"'));
  for (const term of [
    'umask 077',
    '--header @-',
    '--dump-header',
    'KillMode=control-group',
    'TimeoutStopSec=45s',
    'systemctl cat',
    'ip link show dev "$interface"',
    'flock -n 9',
    'ss nft flock',
    'ss -H -uan "sport = :$port"',
    'for port in 51820 51840',
    'systemctl is-active --quiet',
    'sha256sum',
  ])
    assert.ok(script.includes(term), term);
  assert.ok(!script.includes('--location'));
  assert.ok(script.indexOf('\ncheck_available\n') < script.indexOf('curl -q'));
  assert.ok(script.lastIndexOf('\ncheck_available\n') > script.indexOf('curl -q'));
  assert.ok(script.lastIndexOf('\ncheck_available\n') < script.indexOf('mkdir -m 0700'));
  assert.ok(!env.includes('domestic.dns'));
  assert.ok(
    script.includes(
      'PMMAN_DNS_DOMESTIC_RULES_FILE="/opt/pmman-network-node-unit-node/domestic.dns"',
    ),
  );
  for (const name of ['', 'lo', '.', '..', '.internal', '-bad', 'wg\n2', 'x'.repeat(16)])
    assert.throws(() => enrollment.deploymentScript(fixture, { ...draft, interface: name }));
  assert.throws(() =>
    enrollment.environmentFile(fixture, { ...draft, probe_listen: '[::]:51820' }),
  );
  assert.throws(() =>
    enrollment.deploymentScript({ ...fixture, node: { ...fixture.node, nodeId: 'legacy' } }, draft),
  );
  assert.ok(
    !script
      .split('\n')
      .find((line) => line.includes('curl -q'))
      .includes(fixture.node_token),
  );
  fixture.node.name = 'illegal\nextra';
  assert.throws(() => enrollment.environmentFile(fixture, draft));
  fixture.node.nodeId = '../node';
  assert.throws(() => enrollment.deploymentScript(fixture, draft));
});
test('port parser rejects truncated, overlapping, non-decimal and zero ranges', () => {
  assert.deepEqual(forwarding.parseRanges('12000-12002,22'), [
    { start: 22, end: 22 },
    { start: 12000, end: 12002 },
  ]);
  for (const invalid of ['', '0', '20-19', '1-2-3', '1-10,10-20', '2e2', '0x50', '1-65536'])
    assert.throws(() => forwarding.parseRanges(invalid));
  assert.deepEqual(forwarding.parsePorts('444，22;444'), [22, 444]);
  for (const invalid of ['0', '1.5', '0xff', '1e2', 'invalid', '65536', ''])
    assert.throws(() => forwarding.parsePorts(invalid, true));
  assert.equal(forwarding.socketAddress('2001:db8::4', 443), '[2001:db8::4]:443');
});
test('public forward entry IDs stay unique, support the API length and reject dot segments', () => {
  const entries = [{ entry_id: 'shared' }];
  for (const invalid of ['.', '..', 'a'.repeat(129), 'shared'])
    assert.ok(forwarding.entryIdError(invalid, entries, false));
  assert.equal(forwarding.entryIdError('a'.repeat(128), entries, false), '');
  assert.equal(forwarding.entryIdError('shared', entries, true), '');
});
test('quota follows server occupancy until removal is confirmed and counts each lease once', () => {
  const rows = Object.keys(forwarding.states).map((state) => ({
    user_id: 'member',
    state,
    protocols: ['tcp', 'udp'],
  }));
  const counts = quotaUsage([...rows, { user_id: 'other', state: 'released' }]);
  assert.deepEqual([...counts], [['member', 5]]);
});
test('grants must agree with available entries, families, protocols and quota', () => {
  const policy = {
    enabled: true,
    allowed_entry_ids: ['a'],
    allowed_families: ['ipv4'],
    allowed_protocols: ['tcp'],
    max_active_forwards: 1,
  };
  const entries = [{ entry_id: 'a', name: 'A', family: 'ipv4', protocols: ['tcp'], enabled: true }];
  assert.equal(forwarding.validateForwardPolicy(policy, entries, true), '');
  for (const changes of [
    { max_active_forwards: 0 },
    { allowed_protocols: ['udp'] },
    { allowed_families: ['ipv6'] },
    { allowed_entry_ids: ['missing'] },
    { allowed_entry_ids: [] },
  ]) {
    assert.ok(forwarding.validateForwardPolicy({ ...policy, ...changes }, entries, true));
  }
});
test('empty first-use policy is editable without enabling forwarding or mutating the server snapshot', () => {
  const empty = {
    enabled: false,
    max_active_forwards: 0,
    allowed_protocols: [],
    allowed_entry_ids: [],
    allowed_families: [],
    allowed_target_ports: null,
  };
  const draft = forwarding.policyDraft(empty);
  assert.equal(forwarding.validateForwardPolicy(empty, []), '');
  assert.deepEqual(empty.allowed_protocols, []);
  assert.deepEqual(draft.allowed_protocols, ['tcp']);
  assert.deepEqual(draft.allowed_families, ['ipv4', 'ipv6']);
  assert.equal(draft.enabled, false);
  assert.equal(draft.max_active_forwards, 0);
  assert.deepEqual(draft.allowed_entry_ids, []);
  assert.equal(forwarding.validateForwardPolicy(draft, []), '');
});
test('batch user policy snapshots are keyed by user identity and avoid extra requests', async () => {
  const entries = [
    { username: 'same', user_id: 'old', port_forward_policy: { enabled: false } },
    { username: 'same', user_id: 'new', port_forward_policy: { enabled: true } },
  ];
  const policies = await collectPolicies(entries, () =>
    assert.fail('must not issue fallback reads'),
  );
  assert.equal(policies.get('old').enabled, false);
  assert.equal(policies.get('new').enabled, true);
});
test('legacy policy snapshots cap concurrency and fail visibly on incomplete reads', async () => {
  const users = Array.from({ length: 22 }, (_, i) => ({
    username: 'member-' + i,
    user_id: String(i),
  }));
  let working = 0,
    peak = 0;
  const policies = await collectPolicies(users, async ({ username }) => {
    working++;
    peak = Math.max(working, peak);
    await new Promise((resolve) => setImmediate(resolve));
    working--;
    return { username };
  });
  assert.equal(policies.size, users.length);
  assert.deepEqual(policies.get('18'), { username: 'member-18' });
  assert.ok(peak <= 4);
  await assert.rejects(
    collectPolicies(users, async () => {
      throw new Error('unavailable');
    }),
    /unavailable/,
  );
});
test('sessions require an unexpired admin identity with a nonempty token', () => {
  const session = {
    role: 'admin',
    username: 'user',
    user_id: 'id',
    token: randomUUID(),
    must_change_password: false,
    expires_at: new Date(Date.now() + 10000).toISOString(),
  };
  assert.equal(validSession(session), true);
  for (const invalid of [
    { role: 'user' },
    { token: '' },
    { token: ' ' },
    { user_id: '' },
    { expires_at: 'invalid' },
    { expires_at: new Date(0).toISOString() },
  ])
    assert.ok(!validSession({ ...session, ...invalid }));
});
test('overview orders activities by instant and labels released leases accurately', () => {
  const values = [
    { last_seen_at: null },
    { last_seen_at: '2025-01-01T01:00:00+09:00' },
    { last_seen_at: '2024-12-31T20:00:00Z' },
  ];
  assert.deepEqual(status.lastActive(values), [values[2], values[1], values[0]]);
  assert.equal(status.deviceLabel('released'), '已释放');
  assert.equal(status.nodeState({ healthy: true, registered: false, enabled: true }), 'pending');
});
