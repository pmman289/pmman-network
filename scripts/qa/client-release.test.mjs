// No network, credentials, production keys or Windows processes are used.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createHash, generateKeyPairSync, randomBytes, randomUUID, sign } from 'node:crypto';
import {
  checkMetadata,
  masterOrigin,
  runRelease,
  signingBytes,
  verifyManifest,
} from '../client-release.mjs';

const { privateKey, publicKey } = generateKeyPairSync('ed25519');
const publicBase64 = Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url').toString(
  'base64',
);
// In-memory PE resource fixture. There is no executable code or NSIS archive.
// The server tests the actual container and CRC separately.
function packageBytes(version, role = 'update', product = 'Pmman Network') {
  const pad = (bytes) => Buffer.concat([bytes, Buffer.alloc((4 - (bytes.length % 4)) % 4)]);
  const wide = (str) => Buffer.from(str + '\0', 'utf16le');
  function block(key, value, ...children) {
    const string = typeof value === 'string';
    const head = pad(Buffer.concat([Buffer.alloc(6), wide(key)]));
    const data = string ? wide(value) : value;
    const result = Buffer.concat([head, pad(data), ...children]);
    result.writeUInt16LE(result.length);
    result.writeUInt16LE(data.length / (string ? 2 : 1), 2);
    result.writeUInt16LE(Number(string), 4);
    return result;
  }
  const fixed = Buffer.alloc(52);
  fixed.writeUInt32LE(0xfeef04bd);
  const table = block(
    '040904b0',
    Buffer.alloc(0),
    block('ProductName', product),
    block('ProductVersion', version),
    block('FileVersion', version),
    ...(role === null ? [] : [block('PmmanPackageRole', role)]),
  );
  const resource = block(
    'VS_VERSION_INFO',
    fixed,
    block('StringFileInfo', Buffer.alloc(0), table),
    block('VarFileInfo', Buffer.alloc(0), block('Translation', Buffer.from([9, 4, 176, 4]))),
  );
  const image = Buffer.alloc(0x600);
  image.write('MZ');
  image.writeUInt32LE(0x80, 0x3c);
  image.write('PE', 0x80);
  image.writeUInt16LE(0x14c, 0x84);
  image.writeUInt16LE(1, 0x86);
  image.writeUInt16LE(224, 0x94);
  image.writeUInt16LE(0x10b, 0x98);
  image.writeUInt32LE(16, 0x98 + 92);
  image.writeUInt32LE(0x1000, 0x98 + 112);
  image.writeUInt32LE(0x400, 0x98 + 116);
  image.write('.rsrc', 0x178);
  image.writeUInt32LE(0x1000, 0x178 + 12);
  image.writeUInt32LE(0x400, 0x178 + 16);
  image.writeUInt32LE(0x200, 0x178 + 20);
  for (const [pos, id, target] of [
    [0x200, 16, 0x80000020],
    [0x220, 1, 0x80000040],
    [0x240, 1033, 0x60],
  ]) {
    image.writeUInt16LE(1, pos + 14);
    image.writeUInt32LE(id, pos + 16);
    image.writeUInt32LE(target, pos + 20);
  }
  image.writeUInt32LE(0x1080, 0x260);
  image.writeUInt32LE(resource.length, 0x264);
  resource.copy(image, 0x280);
  return image;
}
const testVersion = '0.2.0-alpha.2';
const bytes = packageBytes(testVersion);
const sha256 = createHash('sha256').update(bytes).digest('hex');
const token = randomUUID();
const env = {
  PMMAN_CLIENT_RELEASE_TEST_ISOLATED: '1',
  PMMAN_CLIENT_RELEASE_TEST_TOKEN: token,
  PMMAN_CLIENT_RELEASE_TEST_PUBLIC_KEY: publicBase64,
};
const local = {
  operation: 'admin-test',
  version: testVersion,
  channel: 'beta',
  artifact: 'unit.exe',
  master: 'http://127.0.0.1:18341',
  sha256,
};
const publication = {
  ...local,
  operation: 'publish',
  master: 'https://qa.example.test',
  minSupportedVersion: '0.0.1-alpha',
  releaseNotes: ['检查双栈连接'],
  mandatoryAfter: null,
};
const deploy = { PMMAN_CLIENT_RELEASE_ORIGIN: publication.master, PMMAN_ADMIN_TOKEN: token };
function readFile(path) {
  if (path === local.artifact) return bytes;
  if (path.endsWith('client-update-public-key.txt')) return publicBase64;
  throw new Error('Unexpected file access');
}
function signed(values = {}) {
  const manifest = {
    product: 'pmman-network-client',
    channel: 'beta',
    platform: 'windows',
    arch: 'x64',
    version: local.version,
    minSupportedVersion: publication.minSupportedVersion,
    mandatoryAfter: null,
    installerFile: '0.2.0-alpha.2/update.exe',
    size: bytes.length,
    sha256,
    publishedAt: '2026-10-06T00:00:00Z',
    releaseNotes: publication.releaseNotes,
    ...values,
  };
  manifest.signature = sign(null, signingBytes(manifest), privateKey).toString('base64');
  return manifest;
}
const baseline = signed({ version: '0.1.0', installerFile: '0.1.0/update.exe', active: true });
const json = (value) => Response.json(value);
function metadata(form) {
  return {
    version: form.get('version'),
    minSupportedVersion: form.get('minSupportedVersion'),
    mandatoryAfter: form.get('mandatoryAfter') || null,
    releaseNotes: JSON.parse(form.get('releaseNotes')),
  };
}
function harness(fetcher, environment = env) {
  const saved = [];
  const io = {
    env: environment,
    fetcher,
    readFile,
    save: (manifest) => {
      saved.push(manifest);
      return 'unit.json';
    },
  };
  return { run: (options = local) => runRelease(options, io), saved };
}

test('canonical payload matches the exact Rust serde_json wire-format vector', () => {
  const manifest = signed({
    version: '0.2.0',
    installerFile: '0.2.0/update.exe',
    releaseNotes: [],
    channel: 'stable',
    size: 100,
    sha256: 'a'.repeat(64),
  });
  // Same vector as protocol/src/release.rs. Expected bytes are independent of
  // JS enumeration order and exclude the admin's mutable channel-active flag.
  const expected =
    '{"arch":"x64","channel":"stable","installerFile":"0.2.0/update.exe",' +
    '"mandatoryAfter":null,"minSupportedVersion":"0.0.1-alpha","platform":"windows",' +
    '"product":"pmman-network-client","publishedAt":"2026-10-06T00:00:00Z",' +
    '"releaseNotes":[],"sha256":"' +
    'a'.repeat(64) +
    '","size":100,"version":"0.2.0"}';
  assert.equal(signingBytes({ ...manifest, active: true }).toString(), expected);
  assert.equal(verifyManifest(manifest, publicKey, 'stable'), manifest);
  const utf8 = signed({ releaseNotes: ['中文 / quote " slash \\ 🚀'] });
  assert.equal(verifyManifest(utf8, publicKey, 'beta'), utf8);
});
test('a signature covers all signed metadata and rejects a substituted key or unknown fields', () => {
  const record = signed();
  for (const change of [
    { version: '0.2.1' },
    { channel: 'stable' },
    { installerFile: '../other.exe' },
    { size: 1 },
    { sha256: 'b'.repeat(64) },
    { releaseNotes: [] },
    { unexpected: true },
    { signature: 'bad!' },
  ])
    assert.throws(() => verifyManifest({ ...record, ...change }, publicKey, 'beta'));
  const other = generateKeyPairSync('ed25519').publicKey;
  assert.throws(() => verifyManifest(record, other, 'beta'), /signature/);
});
test('production origins reject credentials and paths, test origins require explicit loopback ports', () => {
  assert.equal(masterOrigin('https://example.test/'), 'https://example.test');
  assert.equal(masterOrigin('http://[::1]:15555/', true), 'http://[::1]:15555');
  for (const url of [
    'http://example.test',
    'https://example.test/p/..',
    'https://user@example.test',
    'https://example.test:0',
    'https://example.test?query',
    'https://example.test/#x',
  ])
    assert.throws(() => masterOrigin(url));
  for (const url of [
    'https://example.test:8443',
    'https://127.0.0.1',
    'http://127.0.0.1:80',
    'http://localhost:18341',
    'http://127.1:18341',
    'http://127.0.0.1:65536',
    'http://127.0.0.1:1234/path',
  ])
    assert.throws(() => masterOrigin(url, true));
});
test('dry-run checks the package, SemVer precedence, note byte counts and real calendar dates before any network access', async () => {
  const options = { ...publication, dryRun: true };
  const { run } = harness(() => assert.fail('No network in dry-run'), {});
  assert.ok((await run(options)).includes('client_release_publish=dry-run-passed'));
  for (const change of [
    { sha256: 'c'.repeat(64) },
    { version: '0.02.1' },
    { version: '0.1.0+build' },
    { version: '1.2.3-pre.01' },
    { minSupportedVersion: '0.2.0' },
    { minSupportedVersion: '0.2.0-alpha.11' },
    { releaseNotes: ['字'.repeat(167)] },
    { releaseNotes: ['line\nline'] },
    { mandatoryAfter: '2026-02-29T17:20:12Z' },
    { mandatoryAfter: '2026-02-23T11:22:00' },
  ])
    await assert.rejects(run({ ...options, ...change }));
  checkMetadata({
    ...publication,
    version: '0.2.0-alpha.10',
    minSupportedVersion: '0.2.0-alpha.2',
    mandatoryAfter: '2026-02-23T11:22:00+08:00',
  });
});
test('setup names and renamed setup packages fail before any credential or network access', async () => {
  const noNetwork = () => assert.fail('must stop before authentication or publication');
  const noFiles = () => assert.fail('must reject a setup filename before reading files');
  for (const artifact of [
    'C:\\drops\\Pmman Network_0.2.0-alpha_no-webview2_x64-setup.exe',
    '/drops/Pmman-Network_0.2.0-alpha_x64-SETUP.EXE',
    'setup.exe',
    'update.zip',
  ]) {
    await assert.rejects(
      runRelease({ ...publication, artifact }, { env: {}, fetcher: noNetwork, readFile: noFiles }),
      /lightweight update/,
    );
  }
  function inspect(data, version = testVersion) {
    const sha256 = createHash('sha256').update(data).digest('hex');
    return runRelease(
      { ...publication, dryRun: true, version, sha256 },
      {
        env: {},
        fetcher: noNetwork,
        readFile: (path) => {
          assert.equal(path, local.artifact);
          return data;
        },
      },
    );
  }
  for (const data of [
    packageBytes(testVersion, 'full'),
    packageBytes(testVersion, 'system-webview'),
    packageBytes(testVersion, 'other'),
    packageBytes(testVersion, null),
    packageBytes(testVersion, 'update', 'Other'),
    packageBytes('0.1.25-alpha'),
    bytes.subarray(0, 650),
    Buffer.concat([packageBytes(testVersion, null), bytes]),
  ])
    await assert.rejects(inspect(data), /lightweight update/);
  const legacy = '0.1.25-alpha';
  await assert.rejects(inspect(packageBytes(legacy, 'full'), legacy), /lightweight update/);
  await assert.rejects(
    inspect(packageBytes('0.2.0-alpha', null), '0.2.0-alpha'),
    /lightweight update/,
  );
  assert.ok(
    (await inspect(packageBytes(legacy, null), legacy)).includes(
      'client_release_publish=dry-run-passed',
    ),
  );
});
test('isolated CRUD ignores deployment credentials and refuses unseeded, occupied or unauthorized channels', async () => {
  const calls = [];
  const list = async (url, init) => {
    calls.push([init.method, url.pathname]);
    return json([]);
  };
  for (const change of [
    { PMMAN_CLIENT_RELEASE_TEST_ISOLATED: '' },
    { PMMAN_CLIENT_RELEASE_TEST_TOKEN: '' },
    { PMMAN_CLIENT_RELEASE_TEST_PUBLIC_KEY: '' },
  ])
    await assert.rejects(harness(list, { ...deploy, ...env, ...change }).run(), /isolated/);
  await assert.rejects(harness(list).run({ ...local, channel: 'stable' }), /isolated/);
  await assert.rejects(harness(list).run({ ...local, master: publication.master }), /loopback/);
  assert.equal(calls.length, 0);
  await assert.rejects(harness(list).run(), /Seed/);
  assert.deepEqual(calls, [['GET', '/v1/admin/client-releases/beta']]);
  const seen = [];
  await assert.rejects(
    harness(async (url, init) => {
      seen.push(init.method);
      return json([signed({ active: true })]);
    }).run(),
    /already exists/,
  );
  assert.deepEqual(seen, ['GET']);
});
test('a denied or lost creation response never triggers a destructive cleanup', async () => {
  for (const mode of ['conflict', 'lost', 'tampered']) {
    const methods = [];
    const { run } = harness(async (_, init) => {
      methods.push(init.method);
      if (init.method === 'GET') return json([baseline]);
      if (mode === 'conflict') return new Response(null, { status: 409 });
      if (mode === 'lost') throw new Error('network');
      return json({ ...signed({ active: true }), signature: 'Bogus' });
    });
    await assert.rejects(run());
    assert.deepEqual(methods, ['GET', 'POST']);
  }
});

test('isolated CRUD validates both release generations, never deletes concurrent replacements and restores the baseline', async () => {
  for (const mode of ['ok', 'replaced', 'stale-delete']) {
    const requests = [];
    let record,
      replacements = 0;
    const { run } = harness(async (url, init) => {
      assert.equal(url.origin, local.master);
      assert.equal(init.redirect, 'error');
      requests.push(init.method);
      if (url.pathname.startsWith('/v1/client/')) {
        assert.equal(init.headers.authorization, undefined);
        if (url.pathname.endsWith('/latest')) {
          const manifest = { ...record };
          delete manifest.active;
          return json({
            available: true,
            manifest,
            download: '/v1/client/releases/beta/' + local.version + '/download',
          });
        }
        return new Response(bytes);
      }
      assert.equal(init.headers.authorization, 'Bearer ' + token);
      assert.ok(url.pathname.startsWith('/v1/admin/client-releases/beta'));
      if (init.method === 'GET')
        return json(record ? [record, { ...baseline, active: false }] : [baseline]);
      if (record) assert.equal(init.headers['if-match'], '"' + record.signature + '"');
      if (init.method === 'DELETE') {
        if (mode === 'stale-delete') return new Response(null, { status: 412 });
        record = null;
        return new Response(null, { status: 204 });
      }
      const form = init.body;
      assert.equal(form.has('package'), !record);
      if (!record) assert.deepEqual(Buffer.from(await form.get('package').arrayBuffer()), bytes);
      const saved = signed({ ...metadata(form), active: true });
      record = mode === 'replaced' && replacements++ === 1 ? signed({ active: true }) : saved;
      return json(saved);
    });
    if (mode === 'ok') {
      assert.ok((await run()).includes('client_release_admin_delete=passed'));
      assert.equal(record, null);
      assert.equal(requests.filter((m) => m === 'DELETE').length, 1);
    } else if (mode === 'replaced') {
      await assert.rejects(run(), /changed/);
      assert.ok(!requests.includes('DELETE'));
    } else await assert.rejects(run(), /412/);
  }
});
test('an inactive signed edit is verified against its authenticated list, without a false latest failure', async () => {
  const active = signed({ version: '0.3.0', active: true });
  const previous = signed({ releaseNotes: ['initial'], active: false });
  let stored = previous;
  const { run, saved } = harness(async (url, init) => {
    assert.ok(url.pathname.startsWith('/v1/admin/client-releases/'));
    if (init.method === 'POST') {
      assert.equal(init.headers['if-match'], '"' + previous.signature + '"');
      stored = signed({ ...metadata(init.body), active: false });
      return json(stored);
    }
    return json([active, stored]);
  }, deploy);
  const status = await run({ ...publication, edit: true });
  assert.equal(saved.length, 1);
  assert.ok(status.includes('client_release_active=false'));
  assert.ok(status.includes('client_release_download=not-active'));
});
test('authenticated requests never redirect, leak headers to public downloads or print server errors', async () => {
  for (const code of [301, 302, 303, 307, 308]) {
    const calls = [];
    const { run } = harness(async (url, init) => {
      calls.push([url.origin, init.redirect]);
      return new Response(token, {
        status: code,
        headers: { location: 'https://other.example.test' },
      });
    }, deploy);
    await assert.rejects(
      run(publication),
      (error) => error.message.includes(String(code)) && !error.message.includes(token),
    );
    assert.deepEqual(calls, [[publication.master, 'error']]);
  }
  await assert.rejects(
    harness(() => assert.fail('must not send unbound credentials'), {
      PMMAN_ADMIN_TOKEN: token,
    }).run(publication),
    /custom master/,
  );
});
test('active releases use exact origin and digest, and refuse redirected manifests and stale downloads', async () => {
  for (const mode of ['ok', 'foreign', 'redirect', 'stale', 'oversize', 'changed']) {
    const calls = [];
    const stored = signed({ active: true });
    const { run, saved } = harness(async (url, init) => {
      calls.push(url.pathname);
      assert.equal(init.redirect, 'error');
      assert.equal(url.origin, publication.master);
      if (url.pathname.startsWith('/v1/admin/')) {
        assert.equal(init.headers.authorization, 'Bearer ' + token);
        return json(init.method === 'GET' ? [stored] : stored);
      }
      assert.equal(init.headers.authorization, undefined);
      if (url.pathname.endsWith('/latest')) {
        const manifest = mode === 'changed' ? signed({ releaseNotes: [] }) : { ...stored };
        delete manifest.active;
        const download =
          mode === 'foreign'
            ? 'https://other.example.test/else'
            : '/v1/client/releases/beta/' + local.version + '/download';
        return json({ available: true, manifest, download });
      }
      if (mode === 'redirect') return new Response(null, { status: 307 });
      return new Response(
        mode === 'stale'
          ? randomBytes(bytes.length)
          : mode === 'oversize'
            ? Buffer.concat([bytes, bytes])
            : bytes,
      );
    }, deploy);
    if (mode === 'ok') {
      assert.ok((await run(publication)).includes('client_release_download=passed'));
      assert.equal(saved.length, 1);
      assert.ok(
        (await run({ ...publication, operation: 'verify' })).includes(
          'client_release_verify=passed',
        ),
      );
    } else {
      await assert.rejects(run(publication));
      assert.equal(saved.length, 0);
      if (mode === 'foreign' || mode === 'changed')
        assert.ok(!calls.some((path) => path.endsWith('/download')));
    }
  }
});
test('a transient login is revoked even on a rejected publication, and no contents are logged', async () => {
  const paths = [];
  const io = {
    env: {},
    readFile: (path) =>
      path === 'ephemeral'
        ? JSON.stringify({ admin_user: 'test', admin_password: randomUUID() })
        : readFile(path),
    fetcher: async (url, init) => {
      paths.push(url.pathname);
      assert.equal(init.redirect, 'error');
      if (url.pathname.endsWith('/login'))
        return json({ role: 'admin', must_change_password: false, token });
      assert.equal(init.headers.authorization, 'Bearer ' + token);
      if (url.pathname.endsWith('/logout')) return new Response(null, { status: 204 });
      return new Response(token, { status: 403 });
    },
  };
  await assert.rejects(
    runRelease({ ...publication, credentialPath: 'ephemeral' }, io),
    (e) => e.message.includes('403') && !e.message.includes(token),
  );
  assert.deepEqual(paths, ['/v1/auth/login', '/v1/admin/client-releases/beta', '/v1/auth/logout']);
});
test('a token explicitly bound to a different master is never sent to the default master', async () => {
  const calls = [];
  const { run } = harness((url) => calls.push(url), deploy);
  await assert.rejects(run({ ...publication, master: 'https://network.pmman.tech' }), /bound/);
  assert.equal(calls.length, 0);
});
test('a nonempty channel without exactly one active signed release fails before publication', async () => {
  const calls = [];
  for (const rows of [[{ ...baseline, active: false }], [baseline, signed({ active: true })]]) {
    const { run } = harness(async (_, init) => {
      calls.push(init.method);
      return json(rows);
    }, deploy);
    await assert.rejects(run({ ...publication, edit: true }), /release list/);
  }
  assert.deepEqual(calls, ['GET', 'GET']);
});
