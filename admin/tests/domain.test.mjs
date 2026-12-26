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
const { collectPolicies } = await source('api/resources');
const { validSession } = await source('auth/session');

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
    '::1:30',
    '[::1]:51840',
  ]) {
    assert.throws(() => network.checkEndpoints(host, 'probe.example.test:51840'));
  }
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
  const saved = network.buildNetwork(draft, original);
  assert.deepEqual(saved.pmmandns_rules, [
    { suffix: 'example.test', upstreams: ['1.1.1.1', '[2001:db8::1]:53'] },
  ]);
  assert.deepEqual(saved.ipv4_split_routes, original.ipv4_split_routes);
  assert.deepEqual(saved.ipv6_split_routes, original.ipv6_split_routes);
  for (const bad of ['bad', 'x=', 'ab=not-an-ip', 'a=b=c']) {
    draft.pmmandns_rules = bad;
    assert.throws(() => network.buildNetwork(draft));
  }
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
  const script = enrollment.deploymentScript(fixture, draft);
  const env = enrollment.environmentFile(fixture, draft);
  assert.ok(env.includes('/var/lib/pmman-network-node-unit-node/wireguard-private.key'));
  assert.ok(env.includes('PMMAN_NODE_BINARY="/opt/pmman-network-node-unit-node/pmman-node"'));
  for (const term of [
    'umask 077',
    '--header @-',
    '--dump-header',
    'KillMode=control-group',
    'TimeoutStopSec=45s',
    'systemctl cat',
    'sha256sum',
  ])
    assert.ok(script.includes(term), term);
  assert.ok(!script.includes('--location'));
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
  const policies = await collectPolicies(users, async (username) => {
    working++;
    peak = Math.max(working, peak);
    await new Promise((resolve) => setImmediate(resolve));
    working--;
    return { username };
  });
  assert.equal(policies.size, users.length);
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
