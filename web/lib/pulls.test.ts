import assert from "node:assert/strict";
import { createHash, createHmac, randomUUID } from "node:crypto";
import test from "node:test";
import { checkRequestSignature, claimInternalNonce, resetInternalWarning } from "./internal-api.ts";
import { type Pull, type PullScope, type pullStore } from "./pull-store.ts";
import { DEFAULT_PROTECTED_PATH_PATTERNS, MAX_LIST_TOTAL, matchesProtectedPath, pullService, recordCheck } from "./pulls.ts";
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

test("incomplete stored evidence hides only the affected pull request or check run", async () => {
  const actor = { iss: "https://issuer.test", sub: "alice", emails: ["alice@example.test"] };
  const validEvidence = { base: oid(0), head: oid(1), target: oid(2), images: { [oid(0)]: ["docs/a"] } };
  const makePull = (number: number, history: Pull["history"]): Pull => ({
    number,
    source: `topic-${number}`,
    target: "main",
    opener: "alice",
    issuer: actor.iss,
    state: "open",
    revision: randomUUID(),
    evidence: validEvidence,
    history,
  });
  const candidates = [
    makePull(1, [validEvidence]),
    makePull(2, [{ ...validEvidence, images: {} }]),
    makePull(3, [{ ...validEvidence, images: { [oid(0)]: [] } }]),
    makePull(4, []),
    makePull(5, [validEvidence]),
    {
      ...makePull(6, [validEvidence]),
      evidence: { ...validEvidence, base: undefined } as unknown as Pull["evidence"],
    },
    makePull(7, [{ ...validEvidence, images: { [oid(0)]: [123 as unknown as string] } }]),
    makePull(8, [{ ...validEvidence, images: { [oid(0)]: ["docs/a\0b"] } }]),
    makePull(9, [{ ...validEvidence, images: { [oid(0)]: [""] } }]),
  ];
  const storedRuns = [
    { name: "broken", state: "completed", conclusion: "success", created_at: "2026-12-21T00:00:00Z", inputs: { ...validEvidence, images: {} } },
    { name: "healthy", state: "completed", conclusion: "success", created_at: "2026-12-21T00:00:01Z", inputs: validEvidence },
  ];
  const compared: unknown[][] = [];
  const store = {
    async candidates() {
      return candidates.map((p) => ({ ...p, history: [...p.history] }));
    },
    async list(allowed: Pull[]) {
      return { items: allowed.map((p) => ({ number: p.number })), total: allowed.length, before: null };
    },
    async detail(p: Pull) {
      return { number: p.number, title: `PR ${p.number}`, description: "", feedback: [] };
    },
    async runs() {
      return storedRuns;
    },
  } as unknown as ReturnType<typeof pullStore>;
  const service = pullService(store, actor, "main", async (items) => {
    compared.push(items);
    return items.map((item) => {
      const req = item as { frozen?: boolean };
      return req.frozen
        ? { evidence: validEvidence, patch: [], writable: true, merged: false }
        : { evidence: validEvidence, patch: [], writable: true };
    });
  });

  const listed = (await service(undefined, { action: "list" })) as { items: { number: number }[]; total: number };
  assert.equal(listed.total, 2);
  assert.deepEqual(
    listed.items.map((item) => item.number),
    [5, 1],
  );
  assert.equal(compared[0].length, 2);
  assert.deepEqual(
    compared[0].map((item) => (item as { source: string }).source),
    ["topic-1", "topic-5"],
  );

  for (const hidden of [2, 3, 4, 6, 7, 8, 9]) {
    await assert.rejects(service(hidden, { action: "view" }), { status: 404, message: "not_found" });
  }

  compared.length = 0;
  const viewed = (await service(1, { action: "view" })) as { number: number; checks: { name: string }[] };
  assert.equal(viewed.number, 1);
  assert.deepEqual(
    viewed.checks.map((c) => c.name),
    ["healthy"],
  );
  assert.equal(compared[1].length, 1);

  for (const corrupt of [
    { base: oid(0), head: oid(1), target: oid(2) },
    { head: oid(1), target: oid(2), images: { [oid(0)]: ["docs/a"] } },
  ]) {
    const rev = randomUUID();
    const corruptStore = {
      async candidates() {
        return [{ ...makePull(1, [validEvidence]), revision: rev }];
      },
      async evidence() {
        return corrupt;
      },
    } as unknown as ReturnType<typeof pullStore>;
    await assert.rejects(
      recordCheck(
        corruptStore,
        1,
        "ci",
        {
          revision: rev,
          key: "build-1",
          name: "Build",
          state: "running",
          inputs: validEvidence,
        },
        async () => async () => assert.fail(),
      ),
      { status: 409, message: "revision_conflict" },
    );
  }
});

test("a list of active requests has an exact total, and only history is counted up to the cap", async () => {
  const actor = { iss: "issuer", sub: "alice", emails: [] };
  const evidence = { base: oid(0), head: oid(1), target: oid(2), images: { [oid(0)]: ["docs/a"] } };
  const rows = (["open", "pending", "merged"] as const).flatMap((state, group) =>
    Array.from({ length: 150 }, (_, i): Pull => ({
      number: group * 150 + i + 1,
      source: "topic",
      target: "main",
      opener: "alice",
      issuer: "issuer",
      state,
      revision: randomUUID(),
      evidence,
      history: [evidence],
    })),
  );
  const descending = (a: { number: number }, b: { number: number }) => b.number - a.number;
  const store = {
    async candidates({ states, before = Infinity, limit }: PullScope) {
      return rows.filter((p) => states!.includes(p.state) && p.number < before).sort(descending).slice(0, limit);
    },
    async list(allowed: Pull[], { state }: { state?: string }) {
      const matches = allowed.filter((p) => !state || p.state === state).sort(descending);
      return { items: matches.slice(0, 30), total: matches.length, before: null };
    },
  } as unknown as ReturnType<typeof pullStore>;
  const service = pullService(store, actor, "main", async (items) =>
    items.map((item) => ((item as { frozen: boolean }).frozen ? { merged: false } : { evidence, patch: [], writable: true })),
  );
  const total = async (state?: string) =>
    ((await service(undefined, { action: "list", ...(state ? { state } : {}) })) as { total: number }).total;
  // The workspace page shows this number as the count of open pull requests.
  assert.equal(await total("open"), 150);
  assert.equal(await total("pending"), 150);
  assert.equal(await total("merged"), MAX_LIST_TOTAL);
  assert.equal(await total(), MAX_LIST_TOTAL);
});

test("the default protected path preset normalizes case and Unicode safely", () => {
  const protectedPaths = [
    ".github/workflows/ci.yml",
    ".org/users.yaml",
    "AGENTS.md",
    "apps/x/CLAUDE.md",
    ".claude/settings.json",
    "skills/foo/SKILL.md",
    ".agents/skills/x/run.sh",
    "Agents.md",
    ".GITHUB/x.yml",
    "apps/x/claude.md",
    "foo/Skills/bar/SKILL.md",
  ];
  for (const path of protectedPaths) assert.equal(matchesProtectedPath(path), true, path);
  assert.equal(matchesProtectedPath("./.GITHUB/x.yml"), true);
  assert.equal(matchesProtectedPath(".github//workflows/ci.yml"), true);
  assert.equal(matchesProtectedPath(".github/./workflows/ci.yml"), true);
  assert.equal(matchesProtectedPath("/apps/e\u0301/CLAUDE.md"), true);
  assert.equal(matchesProtectedPath("apps/é/CLAUDE.md"), true);
  assert.equal(matchesProtectedPath("docs/notes.md"), false);
  assert.equal(matchesProtectedPath("docs/../secrets.txt"), true);
  assert.equal(matchesProtectedPath("bad\0path"), true);
  assert.equal(matchesProtectedPath(".github/" + "a/".repeat(2100) + "ci.yml"), true);
  assert.equal(matchesProtectedPath(""), true);
  assert.ok(DEFAULT_PROTECTED_PATH_PATTERNS.includes(".github/**"));
});

test("a file name that contains a star cannot escape a single-star pattern", () => {
  for (const path of ["docs/*x.md", "docs/**.md", "docs/*.md", "docs/a*b.md", "docs/x.md"]) {
    assert.equal(matchesProtectedPath(path, ["docs/*.md"]), true, path);
  }
  assert.equal(matchesProtectedPath("docs/*x*yz", ["docs/*x*z"]), true);
  assert.equal(matchesProtectedPath("docs/*x.txt", ["docs/*.md"]), false);
  assert.equal(matchesProtectedPath("docs/*/x.md", ["docs/*.md"]), false);
});

test("enabled protected-path merges enforce opaque approval and green-CI gates before claim", async (t) => {
  const actor = { iss: "issuer", sub: "alice", emails: [] };
  const evidence = { base: oid(0), head: oid(1), target: oid(2), images: { [oid(0)]: [".github/workflows/ci.yml"] } };
  const pull: Pull = { number: 1, source: "topic", target: "main", opener: "alice", issuer: "issuer", state: "open", revision: randomUUID(), evidence, history: [evidence] };
  const makeService = (feedback: Array<Record<string, unknown>>, runs: Array<Record<string, unknown>>, path = ".github/workflows/ci.yml") => {
    let claims = 0;
    const store = {
      async candidates() { return [pull]; },
      async detail() { return { number: 1, feedback }; },
      async patch() { return [{ path, diff: "+protected" }]; },
      async runs() { return runs; },
      async claim() { claims++; },
      async finish() {},
    } as unknown as ReturnType<typeof pullStore>;
    const service = pullService(store, actor, "main", async (items) => items.map((item) => {
      const value = item as { strategy?: string; publish?: string };
      if (value.publish) return { outcome: "merged" };
      if (value.strategy) return { intended: "tip" };
      return { evidence, patch: [], writable: true };
    }), undefined, {
      enabled: true,
      protectedPaths: [...DEFAULT_PROTECTED_PATH_PATTERNS],
      requireThirdPartyApproval: true,
      requireGreenCi: true,
    });
    return { service, claims: () => claims };
  };
  const merge = { action: "merge", revision: pull.revision, strategy: "merge", operation: randomUUID() } as const;
  const run = { state: "completed", conclusion: "success", inputs: evidence };
  const olderHeadEvidence = { ...evidence, head: oid(9) };
  const missingPathEvidence = { ...evidence, images: { [oid(0)]: ["docs/other.md"] } };
  for (const [name, feedback, runs, code] of [
    ["self approval", [{ author: "alice", opinion: "approve", revision: pull.revision }], [run], "protected_path_approval_required"],
    ["outdated approval", [{ author: "bob", opinion: "approve", revision: randomUUID() }], [run], "protected_path_approval_required"],
    ["missing CI", [{ author: "bob", opinion: "approve", revision: pull.revision }], [], "protected_path_ci_required"],
    ["pending CI", [{ author: "bob", opinion: "approve", revision: pull.revision }], [{ state: "running", inputs: evidence }], "protected_path_ci_required"],
    ["failed CI", [{ author: "bob", opinion: "approve", revision: pull.revision }], [{ state: "completed", conclusion: "failure", inputs: evidence }], "protected_path_ci_required"],
    ["null CI conclusion", [{ author: "bob", opinion: "approve", revision: pull.revision }], [run, { state: "completed", conclusion: null, inputs: evidence }], "protected_path_ci_required"],
    ["skipped only", [{ author: "bob", opinion: "approve", revision: pull.revision }], [{ state: "completed", conclusion: "skipped", inputs: evidence }], "protected_path_ci_required"],
    ["unattested legacy CI inputs", [{ author: "bob", opinion: "approve", revision: pull.revision }], [{ state: "completed", conclusion: "success", inputs: { job_id: "job-1", head_sha: evidence.head } }], "protected_path_ci_required"],
    ["CI for older head", [{ author: "bob", opinion: "approve", revision: pull.revision }], [{ state: "completed", conclusion: "success", inputs: olderHeadEvidence }], "protected_path_ci_required"],
    ["CI missing PR path", [{ author: "bob", opinion: "approve", revision: pull.revision }], [{ state: "completed", conclusion: "success", inputs: missingPathEvidence }], "protected_path_ci_required"],
    ["another reviewer requests changes", [{ author: "bob", opinion: "approve", revision: pull.revision }, { author: "carol", opinion: "request_changes", revision: pull.revision }], [run], "protected_path_approval_required"],
  ] as const) {
    await t.test(name, async () => {
      const fixture = makeService(feedback, runs);
      await assert.rejects(fixture.service(1, merge), { status: 409, message: code });
      assert.equal(fixture.claims(), 0);
    });
  }
  const oversized = makeService([], [], ".github/" + "a/".repeat(2100) + "ci.yml");
  await assert.rejects(oversized.service(1, merge), { status: 409, message: "protected_path_approval_required" });
  assert.equal(oversized.claims(), 0);

  const succeeds = makeService(
    [
      { author: "bob", opinion: "request_changes", revision: pull.revision },
      { author: "bob", opinion: "approve", revision: pull.revision },
      { author: "bob", opinion: "comment", revision: pull.revision },
    ],
    [
      { state: "completed", conclusion: "success", inputs: evidence },
      { state: "completed", conclusion: "skipped", inputs: evidence },
    ],
  );
  assert.deepEqual(await succeeds.service(1, merge), { state: "merged" });
  assert.equal(succeeds.claims(), 1);

  const hiddenFailed = makeService(
    [{ author: "bob", opinion: "approve", revision: pull.revision }],
    [{ state: "completed", conclusion: "failure", name: "hidden-private-check", inputs: evidence }],
  );
  await assert.rejects(hiddenFailed.service(1, merge), { status: 409, message: "protected_path_ci_required" });
  assert.equal(hiddenFailed.claims(), 0);
});

test("disabled protection and unprotected paths preserve merge behavior", async () => {
  const actor = { iss: "issuer", sub: "alice", emails: [] };
  const evidence = { base: oid(0), head: oid(1), target: oid(2), images: { [oid(0)]: ["docs/notes.md"] } };
  const pull: Pull = { number: 1, source: "topic", target: "main", opener: "alice", issuer: "issuer", state: "open", revision: randomUUID(), evidence, history: [evidence] };
  let claims = 0;
  const store = {
    async candidates() { return [pull]; },
    async patch() { return [{ path: "docs/notes.md", diff: "+notes" }]; },
    async claim() { claims++; },
    async finish() {},
  } as unknown as ReturnType<typeof pullStore>;
  const service = pullService(store, actor, "main", async (items) => items.map((item) => {
    const value = item as { strategy?: string; publish?: string };
    if (value.publish) return { outcome: "merged" };
    if (value.strategy) return { intended: "tip" };
    return { evidence, patch: [], writable: true };
  }), undefined, { enabled: true, protectedPaths: [...DEFAULT_PROTECTED_PATH_PATTERNS], requireThirdPartyApproval: true, requireGreenCi: true });
  assert.deepEqual(await service(1, { action: "merge", revision: pull.revision, strategy: "merge", operation: randomUUID() }), { state: "merged" });
  assert.equal(claims, 1);

  const defaultService = pullService(store, actor, "main", async (items) => items.map((item) => {
    const value = item as { strategy?: string; publish?: string };
    if (value.publish) return { outcome: "merged" };
    if (value.strategy) return { intended: "tip" };
    return { evidence, patch: [], writable: true };
  }));
  assert.deepEqual(await defaultService(1, { action: "merge", revision: pull.revision, strategy: "merge", operation: randomUUID() }), { state: "merged" });
  assert.equal(claims, 2);

  const emptyEnabledService = pullService(store, actor, "main", async (items) => items.map(() => ({ evidence, patch: [], writable: true })), undefined, {
    enabled: true,
    protectedPaths: [],
    requireThirdPartyApproval: true,
    requireGreenCi: true,
  });
  await assert.rejects(
    emptyEnabledService(1, { action: "merge", revision: pull.revision, strategy: "merge", operation: randomUUID() }),
    { status: 500, message: "merge_protection_invalid" },
  );
  assert.equal(claims, 2);
});
