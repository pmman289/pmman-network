import assert from "node:assert/strict";
import { test } from "node:test";
import { randomBytes } from "node:crypto";
import {
  readFile,
  readdir,
  rmdir,
  unlink,
  mkdtemp,
  stat,
} from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { checkPair, fingerprint, createPair } from "../release-keys.mjs";

test("key generation is isolated, unique, and binds both halves and the release fingerprint", async () => {
  const root = await mkdtemp(join(tmpdir(), "pmman-keytest-"));
  try {
    const a = await createPair(root);
    const b = await createPair(root);
    assert.notEqual(a.directory, b.directory);
    assert.notEqual(a.fingerprint, b.fingerprint);
    const read = (pair, name) => readFile(join(pair.directory, name), "ascii");
    const pub = await read(a, "client-update-public-key.txt");
    const seed = await read(a, "client.key");
    const other = await read(b, "client.key");
    assert.equal(checkPair(pub, seed, a.fingerprint), a.fingerprint);
    assert.throws(() => checkPair(pub, other, a.fingerprint), /mismatch/);
    assert.throws(() => checkPair(pub, seed, b.fingerprint), /anchor/);
    assert.deepEqual(Object.keys(a).sort(), ["directory", "fingerprint"]);
    if (process.platform !== "win32") {
      assert.equal(
        (await stat(join(a.directory, "client.key"))).mode & 0o077,
        0,
      );
    }
  } finally {
    for (const name of await readdir(root)) {
      const pair = resolve(root, name);
      assert.ok(name.startsWith("new-") && dirname(pair) === resolve(root));
      for (const file of await readdir(pair)) {
        assert.ok(
          ["client.key", "client-update-public-key.txt"].includes(file),
        );
        await unlink(join(pair, file));
      }
      await rmdir(pair);
    }
    await rmdir(root);
  }
});

test("only canonical standard Base64 32-byte keys are accepted", () => {
  for (const invalid of [
    "",
    "wrong",
    randomBytes(31).toString("base64"),
    randomBytes(32).toString("base64url"),
  ]) {
    assert.throws(() => fingerprint(invalid), /32-byte/);
  }
});
