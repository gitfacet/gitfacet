import assert from "node:assert/strict";
import test from "node:test";
import { DEFAULT_PROTECTED_PATH_PATTERNS, MAX_PROTECTED_PATH_PATTERN_LENGTH, MAX_PROTECTED_PATH_PATTERNS, type MergeProtectionPolicy } from "./pulls.ts";
import { pullProtectionSettings } from "./pull-protection-settings.ts";

const appUrl = "https://web.test";
const repoId = "00000000-0000-4000-8000-000000000001";
const foreignRepoId = "00000000-0000-4000-8000-000000000002";
const policy: MergeProtectionPolicy = {
  enabled: true,
  protectedPaths: [".github/**"],
  requireThirdPartyApproval: true,
  requireGreenCi: true,
  requiredApprovals: 2,
  requireResolvedThreads: true,
  requiredChecks: ["build"],
  requirePullRequestOnDefaultBranch: false,
};

function fixture(role = "org:admin", origin: string | null = appUrl) {
  let saved: MergeProtectionPolicy | null = null;
  let removed = false;
  const deps = {
    session: { userId: "user-1", orgId: "org-1", orgRole: role },
    appUrl,
    async ownsRepo(_org: string, id: string) { return id === repoId; },
    async read() { return saved; },
    async list() { return saved ? [{ repoId, policy: saved }] : []; },
    async save(_org: string, id: string, value: MergeProtectionPolicy, updatedBy: string) {
      assert.equal(id, repoId);
      assert.equal(updatedBy, "user-1");
      saved = value;
    },
    async remove(_org: string, id: string) { assert.equal(id, repoId); saved = null; removed = true; },
  };
  const request = (method: string, body?: unknown, url = appUrl) => new Request(url, {
    method,
    headers: { origin: origin ?? "", "content-type": "application/json" },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  return { deps, request, get saved() { return saved; }, get removed() { return removed; } };
}

test("pull protection settings are admin-only and fail closed on Origin and repository scope", async () => {
  for (const role of ["org:member", null]) {
    const f = fixture(role ?? "org:member");
    if (role === null) f.deps.session.orgId = null;
    assert.equal((await pullProtectionSettings(f.request("PUT", { repoId, ...policy }), f.deps)).status, role === null ? 403 : 403);
  }
  for (const origin of [null, "https://evil.test"]) {
    const f = fixture("org:admin", origin);
    assert.deepEqual(await pullProtectionSettings(f.request("PUT", { repoId, ...policy }), f.deps), { status: 403, body: { error: "bad_origin" } });
  }
  const f = fixture();
  assert.deepEqual(await pullProtectionSettings(f.request("PUT", { repoId: foreignRepoId, ...policy }), f.deps), { status: 404, body: { error: "not_found" } });
  assert.deepEqual(await pullProtectionSettings(f.request("PUT", { repoId, ...policy }), f.deps), { status: 200, body: { policy } });
  assert.deepEqual(await pullProtectionSettings(f.request("GET", undefined, `${appUrl}?repoId=${repoId}`), f.deps), { status: 200, body: { policy } });
  assert.deepEqual(await pullProtectionSettings(f.request("DELETE", { repoId }), f.deps), { status: 200, body: { policy: null } });
  assert.equal(f.saved, null);
  assert.equal(f.removed, true);
});

test("a client that predates the repository rules keeps them when it saves", async () => {
  const older = { repoId, enabled: true, protectedPaths: ["docs/**"], requireThirdPartyApproval: false, requireGreenCi: true };
  const { repoId: _, ...paths } = older;
  const first = fixture();
  assert.deepEqual(await pullProtectionSettings(first.request("PUT", older), first.deps), {
    status: 200,
    body: { policy: { ...paths, requiredApprovals: 0, requireResolvedThreads: false, requiredChecks: [], requirePullRequestOnDefaultBranch: false } },
  });
  const f = fixture();
  await pullProtectionSettings(f.request("PUT", { repoId, ...policy }), f.deps);
  await pullProtectionSettings(f.request("PUT", older), f.deps);
  assert.deepEqual(f.saved, { ...policy, ...paths });
  await pullProtectionSettings(f.request("PUT", { ...older, requiredApprovals: 0 }), f.deps);
  assert.deepEqual(f.saved, { ...policy, ...paths, requiredApprovals: 0 });
});

test("pull protection settings bound the repository rules, which can replace protected paths", async () => {
  const f = fixture();
  const none = { requiredApprovals: 0, requireResolvedThreads: false, requiredChecks: [], requirePullRequestOnDefaultBranch: false };
  const save = async (fields: Record<string, unknown>) =>
    (await pullProtectionSettings(f.request("PUT", { repoId, ...policy, protectedPaths: [], ...none, ...fields }), f.deps)).status;
  for (const fields of [
    {},
    { requiredApprovals: 6 },
    { requiredApprovals: -1 },
    { requiredApprovals: 1.5 },
    { requiredApprovals: null },
    { requireResolvedThreads: "true" },
    { requiredChecks: [""] },
    { requiredChecks: ["has space"] },
    { requiredChecks: ["x".repeat(65)] },
    { requiredChecks: ["build", "build"] },
    { requiredChecks: Array.from({ length: 21 }, (_, i) => `check-${i}`) },
  ])
    assert.equal(await save(fields), 400, JSON.stringify(fields));
  assert.equal(f.saved, null);
  for (const fields of [
    { requiredApprovals: 5 },
    { requireResolvedThreads: true },
    { requiredChecks: ["ci/Build:web_1.2-x"] },
    { requirePullRequestOnDefaultBranch: true },
  ])
    assert.equal(await save(fields), 200, JSON.stringify(fields));
});

test("pull protection settings validate bounded path patterns and JSON content type", async () => {
  const f = fixture();
  for (const body of [
    { repoId, ...policy, protectedPaths: [], requiredApprovals: 0, requireResolvedThreads: false, requiredChecks: [] },
    { repoId, ...policy, protectedPaths: ["x".repeat(MAX_PROTECTED_PATH_PATTERN_LENGTH + 1)] },
    { repoId, ...policy, protectedPaths: ["bad\0path"] },
    { repoId, ...policy, protectedPaths: Array.from({ length: MAX_PROTECTED_PATH_PATTERNS + 1 }, () => "x") },
    { repoId, ...policy, extra: true },
  ]) {
    assert.deepEqual(await pullProtectionSettings(f.request("PUT", body), f.deps), { status: 400, body: { error: "invalid_request" } });
  }
  const wrongContentType = new Request(appUrl, { method: "PUT", headers: { origin: appUrl, "content-type": "text/plain" }, body: JSON.stringify({ repoId, ...policy }) });
  assert.deepEqual(await pullProtectionSettings(wrongContentType, f.deps), { status: 403, body: { error: "forbidden" } });
  assert.deepEqual(await pullProtectionSettings(f.request("GET", undefined, `${appUrl}?repoId=${repoId}`), f.deps), { status: 200, body: { policy: null } });
  assert.deepEqual(await pullProtectionSettings(f.request("PUT", { repoId, ...policy, enabled: false, protectedPaths: [] }), f.deps), { status: 200, body: { policy: { ...policy, enabled: false, protectedPaths: [] } } });
  assert.deepEqual(DEFAULT_PROTECTED_PATH_PATTERNS.length > 0, true);
});
