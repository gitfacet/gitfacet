import assert from "node:assert/strict";
import { createHash, createHmac, randomUUID } from "node:crypto";
import test from "node:test";
import { checkRequestSignature, claimInternalNonce, resetInternalWarning } from "./internal-api.ts";
import { type pullStore } from "./pull-store.ts";
import { recordCheck } from "./pulls.ts";
import { createRateLimiter } from "./rate-limit.ts";

const oid = (index: number) => index.toString(16).padStart(40, "0");
const paths = (count: number) => Array.from({ length: count }, (_, i) => `docs/${i}`);
const images = (count: number, size: number) =>
  Object.fromEntries(Array.from({ length: count }, (_, i) => [oid(i), paths(size)]));

function run(images: Record<string, string[]>) {
  return {
    revision: randomUUID(),
    key: "build-1",
    name: "Build",
    state: "running",
    inputs: { base: oid(0), head: oid(1), target: oid(2), images },
  };
}

test("recordCheck rejects oversized or empty manifests before any lookup or comparison", async (t) => {
  const cases = {
    "no frontiers": {},
    "an empty path list": images(1, 0),
    "129 frontiers": images(129, 1),
    "513 paths at one frontier": images(1, 513),
    "4097 total paths": { ...images(8, 512), [oid(8)]: ["extra"] },
    "more than 256 KiB of UTF-8 input": { [oid(0)]: paths(32).map((path) => path + "界".repeat(3000)) },
  };
  for (const [name, manifest] of Object.entries(cases)) {
    await t.test(name, async (t) => {
      const candidates = t.mock.fn(async () => []);
      const compare = t.mock.fn(async () => []);
      const asOpener = t.mock.fn(async () => compare);
      await assert.rejects(
        recordCheck({ candidates } as ReturnType<typeof pullStore>, 1, "ci", run(manifest), asOpener),
        { status: 400, message: "invalid_request" },
      );
      assert.equal(candidates.mock.callCount(), 0);
      assert.equal(asOpener.mock.callCount(), 0);
      assert.equal(compare.mock.callCount(), 0);
    });
  }
});

test("recordCheck accepts the inclusive manifest limits before looking up the PR", async () => {
  const files = paths(63).map((path) => path.padEnd(4096, "x"));
  files.push("");
  const input = run({ [oid(0)]: files });
  files[63] = "x".repeat(256 * 1024 - Buffer.byteLength(JSON.stringify(input.inputs)));
  assert.equal(Buffer.byteLength(JSON.stringify(input.inputs)), 256 * 1024);
  const candidates = async () => [];
  const store = { candidates } as ReturnType<typeof pullStore>;
  for (const valid of [input, run(images(128, 32)), run(images(1, 512))]) {
    await assert.rejects(
      recordCheck(store, 1, "ci", valid, async () => assert.fail()),
      { status: 404, message: "not_found" },
    );
  }
});

test("signature replay protection scopes a nonce to the method, path and query", (t) => {
  resetInternalWarning();
  t.after(resetInternalWarning);
  const current = "test-secret-0123456789abcdef0123456789";
  const timestamp = String(Math.floor(Date.now() / 1000));
  const nonce = randomUUID();
  const body = Buffer.from("{}");
  const hash = createHash("sha256").update(body).digest("hex");
  function verify(path: string, method = "POST") {
    const canonical = [method, path, timestamp, nonce, hash].join("\n");
    const req = new Request("https://web.test" + path, {
      method,
      headers: {
        "x-gitfacet-timestamp": timestamp,
        "x-gitfacet-nonce": nonce,
        "x-gitfacet-signature": "sha256=" + createHmac("sha256", current).update(canonical).digest("hex"),
      },
    });
    return checkRequestSignature(req, body, { current });
  }
  const path = "/api/internal/pulls";
  assert.equal(verify(path), true);
  assert.equal(verify(path), false);
  assert.equal(verify("/api/internal/check-runs/" + randomUUID()), true);
  assert.equal(verify(path + "?page=1"), true);
  assert.equal(verify(path, "PUT"), true);
  assert.equal(verify(path), false);
});

test("nonce claims reject malformed headers locally and propagate storage failures", async (t) => {
  const query = t.mock.fn(async () => {
    throw new Error("offline");
  });
  const claim = (timestamp: string, nonce: string) =>
    claimInternalNonce(
      { query },
      "fixture",
      new Request("https://web.test/api/internal/pulls", {
        method: "POST",
        headers: { "x-gitfacet-timestamp": timestamp, "x-gitfacet-nonce": nonce },
      }),
    );
  const now = String(Math.floor(Date.now() / 1000));
  assert.equal(await claim("", "nonce"), false);
  assert.equal(await claim("bad", "nonce"), false);
  assert.equal(await claim(now, "bad nonce"), false);
  assert.equal(await claim(now, ""), false);
  assert.equal(query.mock.callCount(), 0);
  await assert.rejects(claim(now, "nonce"), /offline/);
});

test("PR reads, writes and check deliveries have separate 60-second quotas", async () => {
  const limits = createRateLimiter({
    secret: "fixture",
    now: () => 0,
    log: () => {},
    db: {
      async query() {
        throw new Error("offline");
      },
    },
  });
  for (const [scope, max] of [
    ["pulls.read", 240],
    ["pulls.write", 60],
    ["pulls.check", 300],
  ] as const) {
    for (let i = 0; i < max; i++) assert.equal((await limits.take(scope, "same-key")).allowed, true);
    assert.deepEqual(await limits.take(scope, "same-key"), { allowed: false, retryAfter: 60 });
  }
});
