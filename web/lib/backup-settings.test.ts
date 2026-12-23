import assert from "node:assert/strict";
import test from "node:test";
import { backupSettings, mainChange, mayExport, type BackupSettingsDeps } from "./backup-settings.ts";
import { backupStatusText } from "./backup-status.ts";
import type { BackupStatus } from "./backup-store.ts";
import { buildModel } from "./model.ts";

const appUrl = "https://web.test";
const repoId = "00000000-0000-4000-8000-000000000001";
const status: BackupStatus = { repoId, repoSlug: "workspace", target: "acme/backup", active: true, running: false, queued: false, lastError: null, lastSuccessAt: null };

async function acl(files: Record<string, string>) {
  return { sha: "a".repeat(40), model: await buildModel(Object.keys(files).map((path) => ({ path, type: "file" as const })), async (p) => files[p]) };
}
const OPEN = { ".permissions": 'version: 2\ngrants:\n  "@all": read\n  alice: admin\n', "readme.md": "hi" };

test("exporting needs read access to every path, admin or not", async () => {
  assert.equal(mayExport(await acl(OPEN), "alice"), true);
  // A root admin left out of one folder can't export it, nor can someone unknown to the repository.
  const restricted = await acl({ ...OPEN, "hr/.permissions": "version: 2\ninherit: false\ngrants:\n  carol: admin\n", "hr/pay.md": "x" });
  assert.equal(mayExport(restricted, "alice"), false);
  assert.equal(mayExport(restricted, "carol"), true);
  assert.equal(mayExport(await acl(OPEN), null), false);
  assert.equal(mayExport(null, "alice"), false);
  // A malformed rule may have closed a folder.
  assert.equal(mayExport(await acl({ ...OPEN, "hr/.permissions": "version: 2\ngrants: [", "hr/pay.md": "x" }), "alice"), false);
});

function setup(overrides: Partial<BackupSettingsDeps> = {}) {
  const calls: string[] = [];
  const deps: BackupSettingsDeps = {
    session: { userId: "user_alice", orgId: "org_a", orgRole: "org:admin" },
    appUrl,
    repo: async (orgId, id) => (orgId === "org_a" && id === repoId ? { id, workspaceId: "ws" } : null),
    status: async () => status,
    mayExport: async () => true,
    installation: async (_ws, id) => (id === 7 ? { accountId: 22 } : null),
    inspect: async (installationId, accountId, targetId) => { calls.push(`inspect ${installationId} ${accountId} ${targetId}`); return { name: "acme/backup" }; },
    configure: async (input) => { calls.push(`configure ${JSON.stringify(input)}`); return "ok"; },
    start: (id) => { calls.push(`start ${id}`); },
    remove: async () => { calls.push("remove"); return true; },
    retry: async () => { calls.push("retry"); },
    forget: async (_ws, target) => { calls.push(`forget ${target}`); },
    audit: async (action) => { calls.push(action); },
    ...overrides,
  };
  const send = (method: string, body?: unknown, opts: { origin?: string; id?: string } = {}) =>
    backupSettings(new Request(appUrl, { method, headers: { origin: opts.origin ?? appUrl }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) }), opts.id ?? repoId, deps);
  return { calls, send };
}
const BODY = { installation_id: 7, repo_id: 9, accept_full_copy: true };

test("an admin who can read everything binds the name GitHub reports, and it is audited", async () => {
  const s = setup();
  assert.deepEqual(await s.send("PUT", BODY), { status: 201, body: { target: "acme/backup" } });
  assert.deepEqual(s.calls, [
    "inspect 7 22 9",
    `configure ${JSON.stringify({ workspaceId: "ws", repoId, installationId: 7, targetId: 9, target: "acme/backup", userId: "user_alice" })}`,
    "forget acme/backup", "backup.configured", `start ${repoId}`,
  ]);
  assert.equal((await s.send("POST")).status, 200);
  assert.equal((await s.send("DELETE")).status, 200);
  assert.deepEqual(s.calls.slice(5), ["retry", `start ${repoId}`, "remove", "backup.removed"]);
});

test("nobody else can read, choose, retry or stop a backup", async () => {
  const session = { userId: "user_bob", orgId: "org_a", orgRole: "org:member" };
  for (const [overrides, opts, expected] of [
    [{ session: null }, {}, 403], [{ session }, {}, 403], [{}, { origin: "https://evil.test" }, 403],
    [{ session: { ...session, orgId: "org_b", orgRole: "org:admin" } }, {}, 404], [{}, { id: "nope" }, 404],
  ] as const) {
    for (const method of ["PUT", "POST", "DELETE"]) {
      const s = setup(overrides);
      assert.equal((await s.send(method, method === "PUT" ? BODY : undefined, opts)).status, expected);
      assert.deepEqual(s.calls, []);
    }
  }
});

test("an admin without rights on some folder can't export, and learns nothing about it", async () => {
  const s = setup({ mayExport: async () => false });
  assert.deepEqual(await s.send("PUT", BODY), { status: 403, body: { error: "restricted_files" } });
  assert.deepEqual(s.calls, []);
});

test("consent, the installation and the destination are all required", async () => {
  for (const body of [null, {}, { ...BODY, accept_full_copy: false }, { ...BODY, repo_id: "9" }, { ...BODY, target: "x/y" }])
    assert.equal((await setup().send("PUT", body)).status, 400);
  assert.deepEqual(await setup().send("PUT", { ...BODY, installation_id: 8 }), { status: 404, body: { error: "destination_not_found" } });
  for (const [error, code] of [["not_found", 404], ["not_private", 409], ["not_empty", 409]] as const) {
    const s = setup({ inspect: async () => ({ error }) });
    assert.deepEqual(await s.send("PUT", BODY), { status: code, body: { error: `destination_${error}` } });
    assert.deepEqual(s.calls, []);
  }
  const used = setup({ configure: async () => "in_use" });
  assert.deepEqual(await used.send("PUT", BODY), { status: 409, body: { error: "in_use" } });
  assert.ok(!used.calls.some((c) => c === "backup.configured" || c.startsWith("start")));
});

test("status text covers a lost right and a paused backup", () => {
  assert.match(backupStatusText({ ...status, lastError: "access" }), /can no longer read every file/);
  assert.match(backupStatusText({ ...status, active: false, lastError: "diverged" }), /^Paused/);
  assert.equal(backupStatusText({ ...status, running: true }), "Copying main to GitHub…");
  assert.equal(backupStatusText({ ...status, queued: true, lastError: "unavailable" }), "Copying main to GitHub…");
  assert.equal(backupStatusText(status), "Not copied yet");
  assert.equal(backupStatusText({ ...status, lastSuccessAt: "2026-12-23T00:00:00.000Z" }), "Backed up");
});

test("a push to main is recognized whatever its size, and nothing else is", () => {
  const report = (request: object, over: object = {}) => ({ workspace: repoId, repo: "gitfacet-repos/r-1", iss: "https://web.test", sub: "s", request: { trigger_event: "push:main", head_sha: "a".repeat(40), ...request }, ...over });
  const expected = { workspaceId: repoId, repo: "gitfacet-repos/r-1", head: "a".repeat(40) };
  assert.deepEqual(mainChange(report({}), "https://web.test"), expected);
  assert.deepEqual(mainChange(report({ changed_paths: Array.from({ length: 10_000 }, (_, i) => `f${i}`) }), "https://web.test"), expected);
  for (const other of [report({ trigger_event: "push:branch" }), report({ trigger_event: "pull_request" }), report({ head_sha: "x" }), report({}, { workspace: "nope" }), report({}, { iss: "https://evil.test" }), null, {}])
    assert.equal(mainChange(other, "https://web.test"), null);
});
