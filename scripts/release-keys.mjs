// Bootstrap-only tooling. No network access. Never print secret key material,
// accept it on the command line or replace an existing trust anchor.
import {
  createHash,
  createPrivateKey,
  createPublicKey,
  generateKeyPairSync,
  randomBytes,
  sign,
  verify,
} from "node:crypto";
import { lstat, mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const keys = join(root, "artifacts", "release-keys");
const pin = "client-update-public-key.txt";

function decode(encoded) {
  const text = encoded.trim();
  const raw = Buffer.from(text, "base64");
  if (raw.length !== 32 || raw.toString("base64") !== text)
    throw new Error("Expected one 32-byte Base64 key.");
  return raw;
}

export function fingerprint(encoded) {
  return createHash("sha256").update(decode(encoded)).digest("hex");
}

export function checkPair(publicText, seedText, expected) {
  const x = decode(publicText).toString("base64url");
  const d = decode(seedText).toString("base64url");
  const id = fingerprint(publicText);
  if (expected !== id)
    throw new Error("Release trust anchor differs from this checkout.");
  const jwk = { kty: "OKP", crv: "Ed25519", x };
  const pub = createPublicKey({ key: jwk, format: "jwk" });
  let key;
  try {
    key = createPrivateKey({ key: { ...jwk, d }, format: "jwk" });
  } catch (error) {
    // Some Node releases reject inconsistent halves at import, before the
    // challenge below can detect the mismatch. Keep the same public error.
    if (error.code === "ERR_CRYPTO_INVALID_JWK")
      throw new Error("Release key mismatch.");
    throw error;
  }
  const challenge = randomBytes(32);
  if (!verify(null, challenge, pub, sign(null, challenge, key)))
    throw new Error("Release key mismatch.");
  return id;
}

async function readKey(path) {
  const file = await lstat(path);
  if (!file.isFile() || file.nlink !== 1 || file.size > 128)
    throw new Error("Expected a regular key file.");
  return readFile(path, "utf8");
}

export async function createPair(destination) {
  // Create an unselected private directory. The operator chooses whether to
  // provision it at all. Running init twice never overwrites or rotates a key.
  const directory = await mkdtemp(join(destination, "new-"));
  const { privateKey } = generateKeyPairSync("ed25519");
  const { x, d } = privateKey.export({ format: "jwk" });
  const publicText = Buffer.from(x, "base64url").toString("base64");
  const seedText = Buffer.from(d, "base64url").toString("base64");
  const id = checkPair(publicText, seedText, fingerprint(publicText));
  const options = { encoding: "ascii", mode: 0o600, flag: "wx" };
  await writeFile(join(directory, "client.key"), seedText + "\n", options);
  await writeFile(join(directory, pin), publicText + "\n", options);
  return { directory, fingerprint: id };
}

async function main(args) {
  if (args.length === 1 && args[0] === "init") {
    await mkdir(keys, { recursive: true, mode: 0o700 });
    for (const path of [join(root, "artifacts"), keys]) {
      if (!(await lstat(path)).isDirectory())
        throw new Error("Unexpected key directory.");
    }
    console.log(JSON.stringify(await createPair(keys)));
    return;
  }
  const encoded = await readKey(join(root, "config", pin));
  if (args.length === 1 && args[0] === "fingerprint") {
    console.log(fingerprint(encoded));
  } else if (
    args.length === 2 &&
    args[0] === "verify" &&
    /^[a-f0-9]{64}$/.test(args[1])
  ) {
    checkPair(encoded, await readKey(join(keys, "client.key")), args[1]);
    console.log("release_key_match=passed");
  } else {
    throw new Error("Invalid arguments.");
  }
}

if (import.meta.main) {
  main(process.argv.slice(2)).catch(() => {
    // Do not forward crypto, file or argument details to build logs.
    console.error(
      "Signing key check failed. Verify the public key, seed format, file permissions and release fingerprint.",
    );
    process.exitCode = 1;
  });
}
