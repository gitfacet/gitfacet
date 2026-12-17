import { test } from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { MAX_ATTEMPTS, previewFolderAccess, saveFolderAccess, type SaveDeps } from "./permissions-save.ts";

class FakeGitHubError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

const USERS = "version: 2\nusers:\n  etienne:\n    sub: user_e\n  alice:\n    email: alice@acme.test\n  bob:\n    email: bob@acme.test\n";
// etienne is the repository admin: admin on the root folder, so on dev/ too.
const ROOT = 'version: 2\ngrants:\n  "@all": read\n  etienne: admin\n';
const DEV = 'version: 2\ngrants:\n  "alice": admin\n  "bob": read\n';

async function model(files: Record<string, string>) {
  const entries = [
    { path: ".org", type: "dir" as const },
    { path: "dev", type: "dir" as const },
    ...Object.keys(files).map((p) => ({ path: p, type: "file" as const })),
  ];
  return buildModel(entries, async (p) => files[p]);
}
const base = { ".org/users.yaml": USERS, ".permissions": ROOT, "dev/.permissions": DEV };

/** A fake branch: `heads` is the sequence of states seen by successive loadHead calls. */
function fakeRepo(states: { sha: string; files: Record<string, string> }[], opts: { refuse?: FakeGitHubError } = {}) {
  let branch = states[0].sha;
  let loads = 0;
  const log: string[] = [];
  const deps: SaveDeps = {
    async loadHead() {
      const st = states[Math.min(loads++, states.length - 1)];
      branch = st.sha;
      return { sha: st.sha, model: await model(st.files) };
    },
    async headSha() {
      return branch;
    },
    async createCommit(parent, file) {
      log.push(`commit on ${parent}: ${file.path}`);
      return { sha: `new-${parent}` };
    },
    async compareAndSwap(before, after) {
      // Someone pushes right before our swap whenever a later state exists.
      if (loads < states.length) branch = states[loads].sha;
      if (opts.refuse && branch === before) throw opts.refuse;
      if (branch !== before) throw new FakeGitHubError(422, "ref moved");
      log.push(`swap ${before} -> ${after}`);
      branch = after;
    },
    statusOf: (err) => (err instanceof FakeGitHubError ? err.status : null),
  };
  return { deps, log };
}

const alice = { sub: "user_a", emails: ["alice@acme.test"] };
const req = (over: Partial<Parameters<typeof saveFolderAccess>[1]> = {}) => ({
  dir: "dev",
  baseText: DEV,
  body: { inherit: true, grants: [{ principal: "alice", role: "admin" }, { principal: "bob", role: "write" }] },
  identity: alice,
  branch: "main",
  ...over,
});

test("commits on the checked head and swaps the branch from that exact sha", async () => {
  const { deps, log } = fakeRepo([{ sha: "h1", files: base }]);
  const out = await saveFolderAccess(deps, req());
  assert.deepEqual(out, { ok: true, commitSha: "new-h1", path: "dev/.permissions", attempts: 1 });
  assert.deepEqual(log, ["commit on h1: dev/.permissions", "swap h1 -> new-h1"]);
});

test("an unrelated push in between: checks again on the new head and commits on it", async () => {
  const { deps, log } = fakeRepo([
    { sha: "h1", files: base },
    { sha: "h2", files: { ...base, "README.md": "changed" } },
  ]);
  const out = await saveFolderAccess(deps, req());
  assert.equal(out.ok && out.commitSha, "new-h2");
  assert.deepEqual(log, ["commit on h1: dev/.permissions", "commit on h2: dev/.permissions", "swap h2 -> new-h2"]);
});

test("a push in between that removes the editor's admin: refused, nothing swapped", async () => {
  const { deps, log } = fakeRepo([
    { sha: "h1", files: base },
    { sha: "h2", files: { ...base, "dev/.permissions": DEV.replace('"alice": admin', '"alice": read') } },
  ]);
  const out = await saveFolderAccess(deps, req({ baseText: DEV }));
  assert.equal(!out.ok && out.error, "forbidden");
  assert.ok(!log.some((l) => l.startsWith("swap")));
});

test("a push in between that removes the editor's repository admin grant is caught on the new head", async () => {
  const etienne = { sub: "user_e", emails: [] };
  const allowed = fakeRepo([{ sha: "h1", files: base }]);
  assert.equal((await saveFolderAccess(allowed.deps, req({ identity: etienne }))).ok, true, "admin on the root first");
  const { deps, log } = fakeRepo([
    { sha: "h1", files: base },
    { sha: "h2", files: { ...base, ".permissions": ROOT.replace("  etienne: admin\n", "") } },
  ]);
  const out = await saveFolderAccess(deps, req({ identity: etienne }));
  assert.equal(!out.ok && out.error, "forbidden");
  assert.ok(!log.some((l) => l.startsWith("swap")));
});

test("the .permissions file changed since the page loaded: conflict without committing", async () => {
  const { deps, log } = fakeRepo([{ sha: "h1", files: base }]);
  const out = await saveFolderAccess(deps, req({ baseText: 'version: 2\ngrants:\n  "alice": admin\n' }));
  assert.equal(!out.ok && out.error, "conflict");
  assert.deepEqual(log, []);
});

test("not an admin of the folder: forbidden", async () => {
  const { deps } = fakeRepo([{ sha: "h1", files: base }]);
  const out = await saveFolderAccess(deps, req({ identity: { sub: "user_b", emails: ["bob@acme.test"] } }));
  assert.equal(!out.ok && out.error, "forbidden");
});

test("folder access rejects the same subject from another issuer", async () => {
  const issuerUsers = "version: 2\nusers:\n  etienne:\n    iss: https://issuer-a.example/\n    sub: user_e\n  alice:\n    sub: user_a\n  bob:\n    email: bob@acme.test\n";
  const issuerBase = { ".org/users.yaml": issuerUsers, ".permissions": ROOT, "dev/.permissions": DEV };
  const out = await saveFolderAccess(
    fakeRepo([{ sha: "h1", files: issuerBase }]).deps,
    req({ identity: { sub: "user_e", emails: [], iss: "https://issuer-b.example" } }),
  );
  assert.equal(!out.ok && out.error, "forbidden");
});

test("branch protection refuses the swap while main hasn't moved: protected", async () => {
  const { deps } = fakeRepo([{ sha: "h1", files: base }], {
    refuse: new FakeGitHubError(422, "Repository rule violations found. Changes must be made through a pull request."),
  });
  const out = await saveFolderAccess(deps, req());
  assert.equal(!out.ok && out.error, "protected");
});

test("a gateway compare-and-swap conflict returns 409", async () => {
  const { deps, log } = fakeRepo([{ sha: "h1", files: base }], {
    refuse: new FakeGitHubError(409, "The upstream branch changed after the gateway write."),
  });
  const out = await saveFolderAccess(deps, req());
  assert.equal(!out.ok && out.status, 409);
  assert.equal(!out.ok && out.error, "conflict");
  assert.deepEqual(log, ["commit on h1: dev/.permissions"]);
});

test("main keeps moving: gives up after MAX_ATTEMPTS without writing", async () => {
  const states = Array.from({ length: MAX_ATTEMPTS + 2 }, (_, i) => ({ sha: `h${i}`, files: base }));
  const { deps, log } = fakeRepo(states);
  const out = await saveFolderAccess(deps, req());
  assert.equal(!out.ok && out.error, "moved");
  assert.ok(!log.some((l) => l.startsWith("swap")));
});

test("folder access: the diff is for people who may change it, and only the reviewed change is committed", async () => {
  const seen = await previewFolderAccess(fakeRepo([{ sha: "h1", files: base }]).deps, req());
  assert.ok(seen.ok);
  assert.ok(seen.preview.files[0].lines.some((l) => l.kind === "add" && /bob.*write/.test(l.text)));

  for (const identity of [{ sub: "user_b", emails: ["bob@acme.test"] }, { sub: "user_z", emails: [] }]) {
    const out = await previewFolderAccess(fakeRepo([{ sha: "h1", files: base }]).deps, req({ identity }));
    assert.equal(!out.ok && out.status, 403);
    assert.ok(!("preview" in out));
  }

  const ok = fakeRepo([{ sha: "h1", files: base }]);
  assert.equal((await saveFolderAccess(ok.deps, req({ digest: seen.preview.digest }))).ok, true);
  const other = fakeRepo([{ sha: "h1", files: base }]);
  const out = await saveFolderAccess(other.deps, req({ digest: seen.preview.digest, body: { inherit: true, grants: [{ principal: "alice", role: "admin" }, { principal: "bob", role: "admin" }] } }));
  assert.equal(!out.ok && out.error, "changed");
  assert.deepEqual(other.log, []);
});

test("a folder that doesn't inherit must keep someone with Full access", async () => {
  const { deps, log } = fakeRepo([{ sha: "h1", files: base }]);
  const out = await saveFolderAccess(deps, req({ body: { inherit: false, grants: [{ principal: "bob", role: "read" }] } }));
  assert.equal(!out.ok && out.status, 422);
  assert.match(!out.ok ? out.message : "", /doesn't inherit needs someone with Full access/);
  assert.deepEqual(log, []);
  const ok = await saveFolderAccess(deps, req({ body: { inherit: false, grants: [{ principal: "alice", role: "admin" }] } }));
  assert.equal(ok.ok, true);
});

test("the root keeps at least one repository admin", async () => {
  const etienne = { sub: "user_e", emails: [] };
  const { deps, log } = fakeRepo([{ sha: "h1", files: base }]);
  const out = await saveFolderAccess(deps, req({ dir: "", baseText: ROOT, identity: etienne, body: { inherit: true, grants: [{ principal: "@all", role: "read" }] } }));
  assert.equal(!out.ok && out.status, 422);
  assert.match(!out.ok ? out.message : "", /repository admins/);
  assert.deepEqual(log, []);
  // Handing it over to someone else is fine.
  const handed = await saveFolderAccess(deps, req({ dir: "", baseText: ROOT, identity: etienne, body: { inherit: true, grants: [{ principal: "@all", role: "read" }, { principal: "alice", role: "admin" }] } }));
  assert.equal(handed.ok, true);
});

test("closing a subfolder that inherited @all emits historyRewriteWarning", async () => {
  const { deps } = fakeRepo([{ sha: "h1", files: base }]);
  const out = await saveFolderAccess(deps, req({ body: { inherit: false, grants: [{ principal: "alice", role: "admin" }] } }));
  assert.equal(out.ok, true);
  assert.ok(out.ok && out.historyRewriteWarning);
});

test("removing a redundant local @all while still inheriting @all emits no warning", async () => {
  const devWithAll = 'version: 2\ngrants:\n  "@all": read\n  "alice": admin\n  "bob": read\n';
  const { deps } = fakeRepo([{ sha: "h1", files: { ...base, "dev/.permissions": devWithAll } }]);
  const out = await saveFolderAccess(deps, req({ baseText: devWithAll, body: { inherit: true, grants: [{ principal: "alice", role: "admin" }, { principal: "bob", role: "read" }] } }));
  assert.equal(out.ok, true);
  assert.equal(out.ok ? out.historyRewriteWarning : "unexpected", undefined);
});
