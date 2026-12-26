// Node 22.13+. The Windows PowerShell entrypoints check file version resources
// and hold a read-only handle. This layer only consumes a validated update.
import { createHash, createPublicKey, randomUUID, verify } from 'node:crypto';
import {
  readFileSync,
  realpathSync,
  mkdirSync,
  writeFileSync,
  renameSync,
  unlinkSync,
} from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  isUpdateFileName,
  isUpdatePackage,
  readPackageMetadata,
} from '../admin/src/utils/releasePackage.mjs';

const root = resolve(import.meta.dirname, '..');
const production = 'https://network.pmman.tech';
const MiB = 1024 * 1024;
const digest = (data) => createHash('sha256').update(data).digest('hex');
class ReleaseError extends Error {}
function check(condition, message) {
  if (!condition) throw new ReleaseError(message);
}

export function masterOrigin(value, isolated = false) {
  // Validate the original spelling first. URL will otherwise normalize aliases,
  // credentials, backslashes and dot segments before this policy sees them.
  const pattern = isolated
    ? /^https?:\/\/(?:127\.0\.0\.1|\[::1\]):[1-9]\d{3,4}\/?$/
    : /^https:\/\/(?:[a-z0-9.-]+|\[[0-9a-f:]+\])(?::[1-9]\d{0,4})?\/?$/i;
  check(
    typeof value === 'string' && pattern.test(value) && URL.canParse(value),
    isolated
      ? 'Expected an explicit loopback test origin and port.'
      : 'Expected an HTTPS master origin.',
  );
  const url = new URL(value);
  if (isolated) check(Number(url.port) >= 1024, 'Expected an unprivileged test port.');
  return url.origin;
}

// Match the filename-safe SemVer subset used by build-client-update.ps1.
function versionParts(value) {
  const match =
    typeof value === 'string' &&
    value.length <= 120 &&
    /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*))?$/.exec(
      value,
    );
  const pre = match && match[4]?.split('.');
  check(
    match &&
      !pre?.some((part) => /^0\d+$/.test(part)) &&
      match.slice(1, 4).every((part) => BigInt(part) <= 0xffffffffffffffffn),
    'Invalid package version. Use a SemVer without build metadata.',
  );
  return [
    ...match.slice(1, 4).map(BigInt),
    ...(pre ?? [null]).map((v) => (/^\d+$/.test(v) ? BigInt(v) : v)),
  ];
}
function compareVersions(left, right) {
  const a = versionParts(left),
    b = versionParts(right);
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    if (a[i] === b[i]) continue;
    if (a[i] === null || b[i] === null) return a[i] === null ? 1 : -1;
    if (typeof a[i] !== typeof b[i]) return typeof a[i] === 'string' ? 1 : -1;
    return a[i] < b[i] ? -1 : 1;
  }
  return a.length - b.length;
}
export function checkMetadata({ version, minSupportedVersion, mandatoryAfter, releaseNotes }) {
  check(
    compareVersions(minSupportedVersion, version) <= 0,
    'Minimum version exceeds the release version.',
  );
  if (mandatoryAfter) {
    const parts =
      /^(\d{4}-\d{2}-\d{2})T(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.exec(
        mandatoryAfter,
      );
    check(
      parts &&
        Number.isFinite(Date.parse(mandatoryAfter)) &&
        new Date(parts[1]).toISOString().slice(0, 10) === parts[1],
      'MandatoryAfter must be an RFC3339 timestamp.',
    );
  }
  check(
    Array.isArray(releaseNotes) &&
      releaseNotes.length <= 50 &&
      releaseNotes.every(
        (s) => typeof s === 'string' && Buffer.byteLength(s) <= 500 && !/\p{Cc}/u.test(s),
      ),
    'Release notes exceed 50 items, contain control characters or exceed 500 UTF-8 bytes per item.',
  );
}

function decode(value, size) {
  const bytes = typeof value === 'string' && Buffer.from(value, 'base64');
  check(
    bytes?.length === size && bytes.toString('base64') === value,
    'Invalid base64 signing material.',
  );
  return bytes;
}
function publicKey(encoded) {
  return createPublicKey({
    format: 'jwk',
    key: { kty: 'OKP', crv: 'Ed25519', x: decode(encoded.trim(), 32).toString('base64url') },
  });
}

// protocol/src/release.rs serializes a sorted serde_json Map. The admin-only
// active flag and the signature itself are not part of the signed Manifest.
const fields = [
  'arch',
  'channel',
  'installerFile',
  'mandatoryAfter',
  'minSupportedVersion',
  'platform',
  'product',
  'publishedAt',
  'releaseNotes',
  'sha256',
  'size',
  'version',
];
export function signingBytes(manifest) {
  check(
    manifest &&
      Object.keys(manifest).every(
        (key) => fields.includes(key) || key === 'signature' || key === 'active',
      ) &&
      fields.every((key) => Object.hasOwn(manifest, key)),
    'Unexpected release manifest fields.',
  );
  return Buffer.from(JSON.stringify(Object.fromEntries(fields.map((key) => [key, manifest[key]]))));
}
export function verifyManifest(manifest, key, channel) {
  const bytes = signingBytes(manifest);
  check(
    manifest.product === 'pmman-network-client' &&
      ['stable', 'beta'].includes(channel) &&
      manifest.channel === channel &&
      manifest.platform === 'windows' &&
      manifest.arch === 'x64' &&
      Number.isSafeInteger(manifest.size) &&
      manifest.size > 0 &&
      manifest.size <= 64 * MiB &&
      /^[a-f0-9]{64}$/i.test(manifest.sha256) &&
      typeof manifest.installerFile === 'string' &&
      /^[a-zA-Z0-9_.\/-]+\.exe$/.test(manifest.installerFile) &&
      manifest.installerFile.split('/').every((part) => part && part !== '.' && part !== '..') &&
      typeof manifest.publishedAt === 'string' &&
      (manifest.mandatoryAfter === null || typeof manifest.mandatoryAfter === 'string'),
    'Invalid signed release metadata.',
  );
  checkMetadata(manifest);
  check(
    verify(null, bytes, key, decode(manifest.signature, 64)),
    'Release signature verification failed.',
  );
  return manifest;
}

async function readLimited(response, limit) {
  check(
    response.body && Number(response.headers.get('content-length') || 0) <= limit,
    'Unexpected response size.',
  );
  const chunks = [];
  let size = 0;
  for await (const chunk of response.body) {
    size += chunk.length;
    check(size <= limit, 'Response exceeded its size limit.');
    chunks.push(chunk);
  }
  return Buffer.concat(chunks, size);
}

function transport(origin, fetcher) {
  return async (path, { method = 'GET', token, body, match, download } = {}) => {
    const url = new URL(path, origin);
    check(path.startsWith('/v1/') && url.origin === origin, 'Unexpected release endpoint.');
    const headers = { 'cache-control': 'no-cache' };
    if (token) headers.authorization = 'Bearer ' + token;
    if (match) headers['if-match'] = '"' + match + '"';
    if (typeof body === 'string') headers['content-type'] = 'application/json';
    let response;
    try {
      response = await fetcher(url, {
        method,
        headers,
        body,
        redirect: 'error',
        cache: 'no-store',
        signal: AbortSignal.timeout(download || body instanceof FormData ? 300000 : 15000),
      });
    } catch {
      throw new ReleaseError(
        'Master request failed or redirected. Check the release state before retrying.',
      );
    }
    check(
      response.ok && !response.redirected,
      'Master rejected the request (HTTP ' + response.status + ').',
    );
    if (response.status === 204) return null;
    const data = await readLimited(response, download ?? 16 * MiB);
    if (download) return data;
    try {
      return JSON.parse(data.toString('utf8'));
    } catch {
      throw new ReleaseError('Invalid master response.');
    }
  };
}

function saveManifest(manifest) {
  const dir = join(root, 'artifacts');
  mkdirSync(dir, { recursive: true });
  const filename = join(
    dir,
    'client-release-' + manifest.channel + '-' + manifest.version + '.json',
  );
  const temporary = filename + '.' + randomUUID() + '.tmp';
  const signed = { ...manifest };
  delete signed.active;
  try {
    writeFileSync(temporary, JSON.stringify(signed, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
    renameSync(temporary, filename);
  } finally {
    try {
      unlinkSync(temporary);
    } catch (e) {
      if (e.code !== 'ENOENT') throw e;
    }
  }
  return filename;
}

function releaseApi(options, request, key, artifact) {
  const { channel, version } = options;
  const catalog = '/v1/admin/client-releases/' + channel;
  const resource = '/v1/client/releases/' + channel;
  const checkPackage = (record) => {
    verifyManifest(record, key, channel);
    check(
      record.version === version &&
        record.size === artifact.length &&
        record.sha256.toLowerCase() === options.sha256,
      'Release does not match the submitted artifact.',
    );
    return record;
  };
  async function list(token) {
    const all = await request(catalog, { token });
    check(
      Array.isArray(all) &&
        new Set(all.map((row) => row.version)).size === all.length &&
        all.every((row) => typeof row.active === 'boolean') &&
        all.filter((row) => row.active).length === (all.length ? 1 : 0),
      'Unexpected admin release list.',
    );
    return all.map((row) => verifyManifest(row, key, channel));
  }
  async function publish(token, metadata, previous, withPackage = true) {
    const form = new FormData();
    form.set('version', version);
    form.set('minSupportedVersion', metadata.minSupportedVersion);
    form.set('mandatoryAfter', metadata.mandatoryAfter ?? '');
    form.set('releaseNotes', JSON.stringify(metadata.releaseNotes));
    if (withPackage)
      form.set('package', new Blob([artifact]), 'Pmman-Network-' + version + '-x64-update.exe');
    const result = checkPackage(
      await request(catalog + (previous ? '/' + version : ''), {
        method: 'POST',
        token,
        body: form,
        match: previous?.signature,
      }),
    );
    check(
      typeof result.active === 'boolean' &&
        result.minSupportedVersion === metadata.minSupportedVersion &&
        result.mandatoryAfter === (metadata.mandatoryAfter || null) &&
        JSON.stringify(result.releaseNotes) === JSON.stringify(metadata.releaseNotes),
      'Signed metadata differs from the submission. Inspect the channel before retrying.',
    );
    return result;
  }
  async function verifyPublic(expected) {
    const latest = await request(resource + '/latest?platform=windows&arch=x64');
    const path = resource + '/' + version + '/download';
    check(
      latest?.available === true && latest.download === path,
      'Expected version is not active on the public channel.',
    );
    const current = checkPackage(latest.manifest);
    check(
      !expected || current.signature === expected.signature,
      'Published manifest changed during verification.',
    );
    // Always construct the download path locally. Public requests carry no token.
    const bytes = await request(path, { download: artifact.length });
    check(
      bytes.length === artifact.length && digest(bytes) === options.sha256,
      'Public download failed SHA-256 or size verification.',
    );
  }
  async function readBack(token, expected) {
    const record = (await list(token)).find((row) => row.version === version);
    check(
      record?.signature === expected.signature,
      'Release changed during verification. Refresh the channel.',
    );
    return record;
  }
  async function testAdmin(token) {
    const initial = await list(token);
    check(
      !initial.some((row) => row.version === version),
      'Test version already exists. No changes were made.',
    );
    const baseline = initial.find((row) => row.active);
    check(
      baseline,
      'Seed an independent beta version first. The only active version cannot be deleted.',
    );
    const marker = randomUUID();
    const metadata = { minSupportedVersion: version, releaseNotes: [marker] };
    let created;
    try {
      created = await publish(token, metadata);
      await readBack(token, created);
      created = await publish(
        token,
        { ...metadata, releaseNotes: [marker, 'metadata edit'] },
        created,
        false,
      );
      const edited = await readBack(token, created);
      if (edited.active) await verifyPublic(edited);
    } finally {
      // No delete on create failure, lost response or another writer's change.
      // The master checks this signature under the same lock as deletion.
      if (created) {
        const owned = await readBack(token, created);
        const result = await request(catalog + '/' + version, {
          method: 'DELETE',
          token,
          match: owned.signature,
        });
        check(result === null, 'Test release deletion was not confirmed.');
        const final = await list(token);
        check(
          !final.some((row) => row.version === version) &&
            final.find((row) => row.active)?.signature === baseline.signature,
          'Test channel did not return to its baseline.',
        );
      }
    }
  }
  return { list, publish, verifyPublic, readBack, testAdmin };
}

export async function runRelease(
  options,
  {
    env = process.env,
    fetcher = globalThis.fetch,
    readFile = readFileSync,
    save = saveManifest,
  } = {},
) {
  const { operation, version, channel } = options;
  const isolated = operation === 'admin-test';
  check(
    ['publish', 'verify', 'admin-test'].includes(operation) && ['stable', 'beta'].includes(channel),
    'Invalid release operation or channel.',
  );
  const origin = masterOrigin(options.master, isolated);
  if (isolated)
    check(
      channel === 'beta' &&
        env.PMMAN_CLIENT_RELEASE_TEST_ISOLATED === '1' &&
        env.PMMAN_CLIENT_RELEASE_TEST_TOKEN &&
        env.PMMAN_CLIENT_RELEASE_TEST_PUBLIC_KEY,
      'Missing isolated release test configuration.',
    );
  versionParts(version);
  if (operation === 'publish') checkMetadata(options);
  check(
    typeof options.artifact === 'string' && isUpdateFileName(options.artifact),
    'Select a lightweight update .exe instead of a setup installer.',
  );
  const artifact = readFile(options.artifact);
  check(
    artifact.length && artifact.length <= 64 * MiB && digest(artifact) === options.sha256,
    'The local package changed after inspection.',
  );
  check(
    isUpdatePackage(readPackageMetadata(artifact), version, compareVersions),
    'Expected a Pmman Network lightweight update package for the requested version.',
  );
  if (operation === 'publish' && options.dryRun)
    return [
      'client_release_artifact=' + options.artifact,
      'client_release_sha256=' + options.sha256,
      'client_release_publish=dry-run-passed',
    ];
  const key = publicKey(
    isolated
      ? env.PMMAN_CLIENT_RELEASE_TEST_PUBLIC_KEY
      : readFile(join(root, 'config', 'client-update-public-key.txt'), 'utf8'),
  );
  const request = transport(origin, fetcher);
  const api = releaseApi(options, request, key, artifact);
  if (isolated) {
    await api.testAdmin(env.PMMAN_CLIENT_RELEASE_TEST_TOKEN);
    return ['list', 'create', 'edit', 'delete'].map(
      (action) => 'client_release_admin_' + action + '=passed',
    );
  }
  const status = ['client_release_channel=' + channel, 'client_release_version=' + version];
  if (operation === 'verify') {
    await api.verifyPublic();
    return [
      ...status,
      'client_release_manifest=passed',
      'client_release_download=passed',
      'client_release_verify=passed',
    ];
  }

  // An alternative destination cannot implicitly consume the txgz credentials.
  // Use a dedicated credential file or bind the injected token to that origin.
  let token = !options.credentialPath ? env.PMMAN_ADMIN_TOKEN : null;
  if (token)
    check(
      (env.PMMAN_CLIENT_RELEASE_ORIGIN || production) === origin,
      'A custom master requires its own credentials or a token bound to its origin.',
    );
  let ownedToken;
  try {
    if (!token) {
      check(
        origin === production || options.credentialPath,
        'A custom master requires its own credentials or a token bound to its origin.',
      );
      const file = options.credentialPath || join(root, 'artifacts', 'txgz-credentials.json');
      const credentials = JSON.parse(readFile(file, 'utf8').replace(/^\uFEFF/, ''));
      check(
        credentials?.admin_user && credentials.admin_password,
        'Missing private release credentials.',
      );
      const auth = await request('/v1/auth/login', {
        method: 'POST',
        body: JSON.stringify({
          username: credentials.admin_user,
          password: credentials.admin_password,
        }),
      });
      ownedToken = auth?.token;
      check(
        ownedToken && auth.role === 'admin' && auth.must_change_password === false,
        'An administrator with a completed password change is required.',
      );
      token = ownedToken;
    }
    const previous = options.edit
      ? (await api.list(token)).find((r) => r.version === version)
      : null;
    check(!options.edit || previous, 'Cannot edit a version that does not exist.');
    const record = await api.publish(token, options, previous);
    const stored = await api.readBack(token, record);
    if (stored.active) await api.verifyPublic(stored);
    const manifestPath = save(stored);
    return [
      ...status,
      'client_release_manifest=' + manifestPath,
      'client_release_signature=passed',
      'client_release_active=' + stored.active,
      'client_release_download=' + (stored.active ? 'passed' : 'not-active'),
      'client_release_publish=passed',
    ];
  } finally {
    if (ownedToken) {
      try {
        await request('/v1/auth/logout', { method: 'POST', token: ownedToken });
      } catch {
        console.warn('Could not confirm release session revocation.');
      }
    }
  }
}

if (
  import.meta.main ??
  (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url))
) {
  try {
    const [major, minor] = process.versions.node.split('.').map(Number);
    check(
      major > 22 || (major === 22 && minor >= 13),
      'Client release tooling requires Node.js 22.13 or later.',
    );
    const options = JSON.parse(readFileSync(0, 'utf8').replace(/^\uFEFF/, ''));
    console.log((await runRelease(options)).join('\n'));
  } catch (error) {
    // Do not print the raw response, login details, token, or network trace.
    console.error(
      error instanceof ReleaseError
        ? error.message
        : 'Client release failed. Check the package, private configuration and channel state.',
    );
    process.exitCode = 1;
  }
}
