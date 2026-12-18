import { test } from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { handleSyncTarget, type SyncApiDeps } from "./facet-sync-api.ts";
import { decryptSyncToken } from "./facet-sync-crypto.ts";
import { syncBinding } from "./facet-sync-store.ts";

const origin = "https://app.test";
const params = { id: crypto.randomUUID(), targetId: crypto.randomUUID() };
const config = {
  accountId: "a".repeat(32), namespace: "agents", repoPrefix: "test-ci", apiToken: "secret-api-token", serviceAccountName: "agent-ci",
};
const files = {
  ".org/identities.yaml": "version: 3\nidentities:\n  admin: {sub: user_a}\n  member: {sub: user_b, admin: true}\n  agent-ci: {type: service, sub: mch_ci, owner: member}\n",
  ".permissions": "version: 2\ngrants:\n  admin: admin\n  member: read\n",
};
const model = await buildModel([{ path: ".org", type: "dir" }, ...Object.keys(files).map((path) => ({ path, type: "file" as const }))],
  async (path) => files[path as keyof typeof files]);

function fixture(sub: string, owns = true) {
  const calls: unknown[][] = [];
  const deps: SyncApiDeps = {
    origin,
    access: async () => ({
      caller: { sub, emails: [] },
      owns: async (id) => owns && id === "mch_ci",
      deps: { loadHead: async () => ({ model, sha: "head" }), statusOf: () => null,
        readText: async (sha) => { assert.equal(sha, "head"); return files[".org/identities.yaml"]; } },
    }),
    db: { async query(sql, values) {
      calls.push([sql, ...values ?? []]);
      return { rows: [{ id: params.targetId }] } as never;
    } },
    enqueue: (id) => calls.push(["run", id]),
  };
  return { deps, calls };
}

for (const [op, method] of [["list", "GET"], ["configure", "POST"], ["delete", "DELETE"], ["sync", "POST"]] as const) {
  test(`${method} sync-targets ${op} denies a member, even the agent owner with legacy admin flag`, async () => {
    const { deps, calls } = fixture("user_b");
    const req = new Request(origin, { method, headers: { origin }, body: method === "POST" ? JSON.stringify(config) : undefined });
    const result = await handleSyncTarget(req, op, params, deps);
    assert.equal(result.status, 404);
    assert.deepEqual(await result.json(), { error: "not_found" });
    assert.deepEqual(calls, []);
  });
}

test("root admin configures only a locally owned machine and never receives the credential", async () => {
  process.env.FACET_SYNC_ENCRYPTION_KEY = "11".repeat(32);
  const post = () => new Request(origin, { method: "POST", headers: { origin }, body: JSON.stringify(config) });
  const denied = fixture("user_a", false);
  assert.equal((await handleSyncTarget(post(), "configure", params, denied.deps)).status, 404);
  assert.deepEqual(denied.calls, []);
  const { deps, calls } = fixture("user_a");
  const result = await handleSyncTarget(post(), "configure", params, deps);
  assert.equal(result.status, 202);
  assert.deepEqual(await result.json(), { id: params.targetId });
  const ciphertext = calls[0].at(-1) as Buffer;
  assert.ok(!ciphertext.includes(config.apiToken));
  const binding = syncBinding({ machine_id: "mch_ci", service_account_name: "agent-ci", account_id: config.accountId,
    repo_prefix: config.repoPrefix, namespace: config.namespace });
  assert.equal(decryptSyncToken(ciphertext, binding), config.apiToken);
  assert.throws(() => decryptSyncToken(ciphertext, binding + "other"));
  assert.deepEqual(calls[1], ["run", params.targetId]);
  assert.equal((await handleSyncTarget(new Request(origin), "list", params, deps)).status, 200);
  assert.doesNotMatch(String(calls[2][0]), /token|SELECT \*/i);
  for (const op of ["sync", "delete"] as const) {
    assert.equal((await handleSyncTarget(post(), op, params, deps)).status, 202);
    assert.deepEqual(calls.at(-2)?.slice(1), [params.id, params.targetId, op === "delete"]);
    assert.deepEqual(calls.at(-1), ["run", params.targetId]);
    assert.equal((await handleSyncTarget(new Request(origin), op, params, deps)).status, 403);
  }
});
