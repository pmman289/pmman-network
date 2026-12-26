// Invoked only by isolated_release.py in the temporary PostgreSQL namespace.
// Request bodies and authentication material must never reach diagnostics.
import assert from "node:assert/strict";
import { createHash, createPublicKey } from "node:crypto";
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { networkInterfaces } from "node:os";
import { join } from "node:path";
import { runRelease, verifyManifest } from "../client-release.mjs";

const origin = "http://127.0.0.1:18787";
const admin = "/v1/admin/client-releases/beta";
const client = "/v1/client/releases/beta";
const latest = client + "/latest?platform=windows&arch=x64";
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
const quote = (value) => '"' + value + '"';
const [network, oldVersion, newVersion] = process.argv.slice(2);
let stage = "isolation checks";
let httpFailure = "";
let token;
let key;

function input(version) {
  assert.match(version, /^\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?$/);
  const name = "Pmman-Network-" + version + "-x64-update.exe";
  const artifact = join("artifacts", name);
  const bytes = readFileSync(artifact);
  const sha256 = digest(bytes);
  console.log("INPUT", version, bytes.length, sha256);
  return { name, version, artifact, bytes, sha256 };
}

function form(pkg, bytes, changes = {}) {
  const fields = new FormData();
  const values = {
    version: pkg.version,
    minSupportedVersion: oldVersion,
    mandatoryAfter: "",
    releaseNotes: JSON.stringify(["中文发布说明", 'quotes " \\ 🚀']),
    ...changes,
  };
  for (const [name, value] of Object.entries(values)) fields.set(name, value);
  if (bytes) fields.set("package", new Blob([bytes]), pkg.name);
  return fields;
}

async function request(
  path,
  expected = 200,
  { body, match, method, errorPattern } = {},
) {
  assert.ok(path.startsWith("/v1/"));
  const headers = {};
  if (path.startsWith("/v1/admin/")) headers.authorization = "Bearer " + token;
  if (match) headers["if-match"] = quote(match);
  const response = await fetch(origin + path, {
    method: method ?? (body ? "POST" : "GET"),
    headers,
    body,
    redirect: "error",
    signal: AbortSignal.timeout(15000),
  });
  if (![expected].flat().includes(response.status)) {
    httpFailure = "expected HTTP " + expected + ", got " + response.status;
    throw new Error();
  }
  // A channel pointer or a negative result can change without changing its URL.
  assert.equal(response.headers.get("cache-control"), "no-store");
  if (response.status >= 400) {
    const failure = (await response.json()).error;
    assert.equal(typeof failure, "string");
    if (errorPattern) assert.match(failure, errorPattern);
  }
  return response;
}

function signed(record, pkg, active) {
  verifyManifest(record, key, "beta");
  assert.equal(record.active, active);
  assert.equal(record.version, pkg.version);
  assert.equal(record.size, pkg.bytes.length);
  assert.equal(record.sha256, pkg.sha256);
  assert.equal(
    record.installerFile,
    pkg.version + "/pmman-network-" + pkg.sha256 + ".exe",
  );
  assert.ok(Number.isFinite(Date.parse(record.publishedAt)));
  return record;
}

async function published(record, pkg) {
  const data = await (await request(latest)).json();
  assert.equal(data.available, true);
  const path = client + "/" + pkg.version + "/download";
  assert.equal(data.download, path);
  const manifest = signed(data.manifest, pkg, undefined);
  assert.equal(manifest.signature, record.signature);
  const download = await request(path);
  for (const [name, value] of Object.entries({
    "content-type": "application/octet-stream",
    "content-length": String(pkg.bytes.length),
    "x-pmman-client-version": pkg.version,
    "x-pmman-client-sha256": pkg.sha256,
    etag: quote(pkg.sha256),
  })) {
    assert.equal(download.headers.get(name), value);
  }
  const bytes = Buffer.from(await download.arrayBuffer());
  assert.equal(digest(bytes), pkg.sha256);
  assert.ok(bytes.equals(pkg.bytes));
}

async function rejectedUploads(previous, next) {
  const corrupt = Buffer.from(next.bytes);
  corrupt[Math.floor(corrupt.length / 2)] ^= 1;
  for (const [name, body] of [
    ["missing package", form(next)],
    ["wrong PE version", form(next, previous.bytes)],
    ["truncated NSIS payload", form(next, next.bytes.subarray(0, -128))],
    ["changed NSIS payload", form(next, corrupt)],
    ["wrong filename", form({ ...next, name: "upload.zip" }, next.bytes)],
    [
      "first-install filename",
      form(
        {
          ...next,
          name: "Pmman_Network_" + next.version + "_no-webview2_x64-setup.exe",
        },
        next.bytes,
      ),
    ],
    [
      "minimum exceeds release",
      form(next, next.bytes, { minSupportedVersion: "99999.0.0" }),
    ],
    [
      "invalid required date",
      form(next, next.bytes, { mandatoryAfter: "2026-02-29T00:00:00Z" }),
    ],
    [
      "long UTF-8 note",
      form(next, next.bytes, {
        releaseNotes: JSON.stringify(["字".repeat(167)]),
      }),
    ],
  ]) {
    stage = name;
    await request(admin, 400, { body });
  }
  assert.deepEqual(await (await request(admin)).json(), []);
  console.log("PASS rejected invalid uploads and metadata without publishing");
}

async function concurrentEdits(created, next) {
  const path = admin + "/" + next.version;
  stage = "conditional metadata race";
  const mandatoryAfter = "2031-01-02T03:04:05+08:00";
  const attempts = await Promise.all(
    ["first edit", "second edit"].map((note) =>
      request(path, [200, 412], {
        match: created.signature,
        body: form(next, null, {
          mandatoryAfter,
          releaseNotes: JSON.stringify([note]),
        }),
      }),
    ),
  );
  assert.deepEqual(attempts.map((r) => r.status).sort(), [200, 412]);
  const winner = attempts.findIndex((r) => r.status === 200);
  const edited = signed(await attempts[winner].json(), next, true);
  assert.deepEqual(edited.releaseNotes, [
    winner === 0 ? "first edit" : "second edit",
  ]);
  assert.equal(edited.mandatoryAfter, mandatoryAfter);
  assert.equal(edited.publishedAt, created.publishedAt);
  assert.notEqual(edited.signature, created.signature);
  stage = "stale delete";
  await request(path, 412, { method: "DELETE", match: created.signature });
  await published(edited, next);
  console.log(
    "PASS competing If-Match edits returned 200 and 412, stale DELETE returned 412",
  );
  return edited;
}

async function corruptionChecks(record, next) {
  const dir = join("artifacts", "CLIENT_RELEASE", "beta");
  const manifestPath = join(dir, "manifest.json");
  const original = readFileSync(manifestPath);
  const altered = {
    ...JSON.parse(original),
    releaseNotes: ["changed after signing"],
  };
  assert.throws(() => verifyManifest(altered, key, "beta"), /signature/);
  const installerPath = join(dir, record.installerFile);
  const payload = Buffer.from(next.bytes);
  payload[Math.floor(payload.length / 2)] ^= 1;
  for (const [name, path, before, after] of [
    ["bad signature", manifestPath, original, JSON.stringify(altered)],
    ["bad SHA-256, same size", installerPath, next.bytes, payload],
  ]) {
    stage = name;
    try {
      writeFileSync(path, after);
      await request(latest, 503);
      await request(client + "/" + next.version + "/download", 503);
    } finally {
      writeFileSync(path, before);
    }
    await published(record, next);
  }
  console.log(
    "PASS tampered signed metadata and package rejected, restored downloads match",
  );
}

async function main() {
  assert.equal(process.ppid, 1);
  assert.match(process.cwd(), /^\/root\/pmman-release-qa-[\w-]+$/);
  assert.equal(String(statSync("/proc/self/ns/net").ino), network);
  assert.deepEqual(Object.keys(networkInterfaces()), ["lo"]);
  token = readFileSync(0, "utf8");
  assert.ok(token);
  const publicKey = readFileSync(
    "config/client-update-public-key.txt",
    "utf8",
  ).trim();
  key = createPublicKey({
    format: "jwk",
    key: {
      kty: "OKP",
      crv: "Ed25519",
      x: Buffer.from(publicKey, "base64").toString("base64url"),
    },
  });
  const previous = input(oldVersion);
  const next = input(newVersion);
  const unavailable = { available: false, manifest: null, download: null };
  assert.deepEqual(await (await request(latest)).json(), unavailable);
  await rejectedUploads(previous, next);
  const initial = existsSync("artifacts/initial.exe")
    ? readFileSync("artifacts/initial.exe")
    : null;
  if (initial) {
    stage = "first installer renamed as a lightweight update";
    assert.notEqual(digest(initial), next.sha256);
    await request(admin, 400, {
      body: form(next, initial),
      errorPattern: /轻量更新包/,
    });
    assert.deepEqual(await (await request(admin)).json(), []);
    console.log(
      "PASS renamed same-version first installer rejected by its embedded role",
    );
  }

  stage = "seed signed baseline";
  const seed = await request(admin, 200, {
    body: form(previous, previous.bytes),
  });
  const baseline = signed(await seed.json(), previous, true);
  await published(baseline, previous);
  await request(admin + "/" + previous.version, 409, {
    method: "DELETE",
    match: baseline.signature,
  });
  console.log(
    "PASS signed historical package, exact public download, sole release protected",
  );

  stage = "release tool beta admin-test";
  const report = await runRelease(
    {
      operation: "admin-test",
      channel: "beta",
      version: next.version,
      master: origin,
      artifact: next.artifact,
      sha256: next.sha256,
    },
    {
      env: {
        PMMAN_CLIENT_RELEASE_TEST_ISOLATED: "1",
        PMMAN_CLIENT_RELEASE_TEST_TOKEN: token,
        PMMAN_CLIENT_RELEASE_TEST_PUBLIC_KEY: publicKey,
      },
    },
  );
  assert.ok(report.includes("client_release_admin_delete=passed"));
  await published(baseline, previous);
  console.log(
    "PASS client-release.mjs real admin-test, signed edit, download and rollback",
  );

  stage = "candidate publication and duplicate conflict";
  const result = await request(admin, 200, { body: form(next, next.bytes) });
  const created = signed(await result.json(), next, true);
  if (initial) {
    stage = "refuse replacement with a first installer";
    await request(admin + "/" + next.version, 400, {
      body: form(next, initial),
      match: created.signature,
      errorPattern: /轻量更新包/,
    });
    await published(created, next);
    console.log(
      "PASS failed replacement with first installer preserves the signed update",
    );
  }
  await request(admin, 409, { body: form(next, next.bytes) });
  await request(client + "/" + previous.version + "/download", 404);
  assert.deepEqual(
    await (await request(client + "/latest?arch=arm64")).json(),
    unavailable,
  );
  assert.deepEqual(
    await (await request("/v1/client/releases/stable/latest")).json(),
    unavailable,
  );
  assert.deepEqual(await (await request(admin)).json(), [
    created,
    { ...baseline, active: false },
  ]);
  await published(created, next);
  console.log(
    "PASS signed candidate, duplicate 409, inactive 404, channel and architecture filters",
  );

  const edited = await concurrentEdits(created, next);
  await corruptionChecks(edited, next);
  stage = "conditional delete and fallback";
  const path = admin + "/" + next.version;
  await request(path, 204, { method: "DELETE", match: edited.signature });
  await request(path, 404, { method: "DELETE", match: edited.signature });
  await request(client + "/" + next.version + "/download", 404);
  assert.deepEqual(await (await request(admin)).json(), [baseline]);
  await published(baseline, previous);
  console.log(
    "PASS conditional deletion restored the original signed baseline and bytes",
  );
}

try {
  await main();
} catch (error) {
  const line = error.stack?.match(/isolated_release\.mjs:\d+:\d+/)?.[0];
  console.error("FAIL", stage, httpFailure, line ?? "");
  process.exitCode = 1;
}
