// Web console crypto must match the apps (ss-account): run `node console_test.mjs`.
// Checks the key derivation (Argon2id + HMAC labels), the command MAC and the
// sealed-blob format against vectors produced by the Rust code.
import { readFileSync } from "node:fs";
import { webcrypto as crypto } from "node:crypto";
import assert from "node:assert/strict";
import vm from "node:vm";

const dir = new URL(".", import.meta.url);
const ctx = { globalThis: {}, self: {}, window: {}, WebAssembly, TextEncoder, TextDecoder, console };
ctx.globalThis = ctx;
vm.createContext(ctx);
vm.runInContext(readFileSync(new URL("argon2.umd.min.js", dir), "utf8"), ctx);
const hashwasm = ctx.hashwasm;
const enc = new TextEncoder();
const hex = (b) => Buffer.from(b).toString("hex");
async function hmac(key, msg) {
  const k = await crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return new Uint8Array(await crypto.subtle.sign("HMAC", k, typeof msg === "string" ? enc.encode(msg) : msg));
}

// 1. Command MAC (same construction as console.js send()).
const ck = await hmac(new Uint8Array(32).fill(1), "antitheft-v1");
assert.equal(hex(await hmac(ck, "ss-cmd-v1|42|locate|00112233445566778899aabbccddeeff|1800000000|")),
  "9c21c72ca46a1d1885143b4728ca2b0ce49b8fb10dca8f6c29076dd7052f211a");

// 2. Key derivation with the test KDF (m=64 KiB, t=1): vector from ss-account.
const vec = JSON.parse(readFileSync(new URL("kdf_vector.json", dir), "utf8"));
const master = await hashwasm.argon2id({ password: vec.password, salt: "secureshield-account|" + vec.email,
  parallelism: 1, iterations: vec.t, memorySize: vec.m_kib, hashLength: 32, outputType: "binary" });
assert.equal(hex(await hmac(master, "auth")), vec.auth_key);
const sync = await hmac(master, "sync");

// 3. A location sealed by the Rust side opens with WebCrypto.
const blob = Buffer.from(vec.sealed_location, "base64");
assert.equal(blob[0], 1);
const k = await crypto.subtle.importKey("raw", sync, "AES-GCM", false, ["decrypt"]);
const pt = await crypto.subtle.decrypt({ name: "AES-GCM", iv: blob.subarray(1, 13),
  additionalData: enc.encode("ss-sync-v1|location") }, k, blob.subarray(13));
assert.deepEqual(JSON.parse(Buffer.from(pt).toString()), vec.location);
console.log("console crypto: ok");
