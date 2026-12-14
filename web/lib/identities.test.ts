import { test } from "node:test";
import assert from "node:assert/strict";
import { resolve } from "./acl.ts";
import { applyChange, IdentityError, parseIdentities, parseRequest, type IdentityChange } from "./identities.ts";
import { buildModel } from "./model.ts";
import { createServiceAccount, mintServiceToken, removeIdentity, type MachineClient, type MachineOwnership } from "./service-accounts.ts";
import { mayReadDirectory, previewRemoval, saveIdentityChange, type IdentityDeps } from "./identities-save.ts";

const LEGACY = "version: 2\n# Directory of people\nusers:\n  etienne:\n    admin: true\n    sub: user_e\n  alice:\n    email: alice@acme.test\n";
const IDS =
  "version: 3\nidentities:\n  etienne:\n    admin: true\n    sub: user_e\n  alice:\n    email: alice@acme.test\n  bob:\n    sub: user_b\n  agent-ci:\n    type: service\n    owner: alice\n    sub: mch_ci\n";
const ROOT = 'version: 2\ngrants:\n  "@all": read\n';
const PRIVATE = 'version: 2\ninherit: false\ngrants:\n  etienne: admin\n';

async function model(files: Record<string, string>) {
  const entries = [
    { path: ".org", type: "dir" as const },
    { path: "dev", type: "dir" as const },
    ...Object.keys(files).map((p) => ({ path: p, type: "file" as const })),
  ];
  return buildModel(entries, async (p) => files[p]);
}
const dirFile = (files: Record<string, string>) => {
  const path = files[".org/identities.yaml"] !== undefined ? ".org/identities.yaml" : ".org/users.yaml";
  return { path, text: files[path] };
};
const apply = async (files: Record<string, string>, change: IdentityChange) => applyChange(dirFile(files), await model(files), change);
const err = (code: string) => (e: unknown) => e instanceof IdentityError && e.code === code;

test("reads people and service accounts, current and legacy format", () => {
  const ids = parseIdentities(IDS);
  assert.deepEqual(
    ids.map((i) => [i.name, i.type, i.admin, i.owner ?? null]),
    [
      ["etienne", "user", true, null],
      ["alice", "user", false, null],
      ["bob", "user", false, null],
      ["agent-ci", "service", false, "alice"],
    ],
  );
  assert.deepEqual(
    parseIdentities(LEGACY).map((i) => i.name),
    ["etienne", "alice"],
  );
});

test("the model reads identities.yaml, else users.yaml", async () => {
  const m = await model({ ".org/identities.yaml": IDS, ".permissions": ROOT });
  assert.equal(m.org.directoryPath, ".org/identities.yaml");
  assert.deepEqual(m.org.admins, ["etienne"]);
  const legacy = await model({ ".org/users.yaml": LEGACY, ".permissions": ROOT });
  assert.equal(legacy.org.directoryPath, ".org/users.yaml");
});

test("service accounts are not in @all and never more than write", async () => {
  const m = await model({ ".org/identities.yaml": IDS, ".permissions": ROOT, "dev/.permissions": 'version: 2\ngrants:\n  agent-ci: admin\n' });
  assert.equal(resolve(m, "bob", "", "dir").role, "read");
  assert.equal(resolve(m, "agent-ci", "", "dir").role, "none");
  assert.equal(resolve(m, "agent-ci", "dev", "dir").role, "write");
});

test("adding a person to a legacy directory renames it, keeping comments", async () => {
  const edit = await apply({ ".org/users.yaml": LEGACY }, { action: "add_user", name: "zoe", email: "Zoe@Acme.test".toLowerCase(), admin: false });
  assert.deepEqual(
    edit.files.map((f) => [f.path, f.text === null]),
    [
      [".org/identities.yaml", false],
      [".org/users.yaml", true],
    ],
  );
  const text = edit.files[0].text!;
  assert.match(text, /^version: 3\n# Directory of people\nidentities:\n/);
  assert.match(text, /  zoe:\n    email: zoe@acme.test\n/);
  assert.match(edit.message, /^chore\(org\): add zoe to \.org\/identities\.yaml/);
  assert.match(edit.message, /Rename \.org\/users\.yaml/);
});

test("adding a service account writes type, owner and machine", async () => {
  const edit = await apply({ ".org/identities.yaml": IDS }, { action: "add_service", name: "agent-bot", owner: "etienne", sub: "mch_bot", iss: "https://app.acme.test/api/auth" });
  assert.equal(edit.files.length, 1);
  assert.match(edit.files[0].text!, /  agent-bot:\n    type: service\n    owner: etienne\n    iss: https:\/\/app\.acme\.test\/api\/auth\n    sub: mch_bot\n/);
});

test("invalid changes are refused", async () => {
  const f = { ".org/identities.yaml": IDS, ".permissions": ROOT };
  await assert.rejects(apply(f, { action: "add_user", name: "alice", email: "a2@acme.test", admin: false }), err("exists"));
  await assert.rejects(apply(f, { action: "add_user", name: "zoe", email: "alice@acme.test", admin: false }), err("exists"));
  await assert.rejects(apply(f, { action: "add_user", name: "agent-zoe", email: "z@acme.test", admin: false }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_user", name: "Zoé", email: "z@acme.test", admin: false }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_service", name: "bot", owner: "etienne", sub: "mch_x" }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_service", name: "agent-x", owner: "agent-ci", sub: "mch_x" }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_service", name: "agent-x", owner: "nobody", sub: "mch_x" }), err("invalid"));
  // No owner: allowed, written without the key.
  const noOwner = await apply(f, { action: "add_service", name: "agent-x", sub: "mch_x" });
  assert.match(noOwner.files[0].text!, /  agent-x:\n    type: service\n    sub: mch_x\n/);
  assert.equal(noOwner.message, "chore(org): add service account agent-x");
  await assert.rejects(apply(f, { action: "remove", name: "etienne" }), err("last_admin"));
  await assert.rejects(apply(f, { action: "remove", name: "nobody" }), err("not_found"));
  const ok = await apply(f, { action: "remove", name: "bob" });
  assert.doesNotMatch(ok.files[0].text!, /bob/);
});

test("adding a member binds their account, and refuses someone already listed", async () => {
  const files = { ".org/identities.yaml": IDS, ".permissions": ROOT };
  const iss = "https://app.test/api/auth";
  const edit = await apply(files, { action: "add_member", name: "marie", admin: false, iss, sub: "user_m", email: "marie@acme.test" });
  const marie = parseIdentities(edit.files[0].text!).find((i) => i.name === "marie");
  assert.deepEqual(marie, { name: "marie", type: "user", admin: false, iss, sub: "user_m", email: undefined, owner: undefined });
  const add = (change: Partial<Extract<IdentityChange, { action: "add_member" }>>) => apply(files, { action: "add_member", name: "new", admin: false, iss, sub: "user_m", ...change });
  await assert.rejects(add({ name: "bob" }), err("exists")); // name taken
  await assert.rejects(add({ sub: "user_b" }), err("exists")); // account already bound to bob
  await assert.rejects(add({ email: "alice@acme.test" }), err("exists")); // recognized as alice by email
  await assert.rejects(add({ name: "agent-x" }), err("invalid"));
  assert.throws(() => parseRequest({ action: "add_member", name: "x", userId: "mch_ci" }), err("invalid"));
});

test("requests from the browser never carry a machine id", () => {
  assert.deepEqual(parseRequest({ action: "add_service", name: " Agent-CI ", owner: "alice", sub: "mch_evil" }), { action: "add_service", name: "agent-ci", owner: "alice" });
  assert.deepEqual(parseRequest({ action: "add_service", name: "agent-x", owner: "" }), { action: "add_service", name: "agent-x" });
  assert.throws(() => parseRequest({ action: "drop_table", name: "x" }), err("invalid"));
  assert.throws(() => parseRequest({ action: "remove" }), err("invalid"));
  assert.throws(() => parseRequest({ action: "remove", name: "bob" }), err("invalid")); // not reviewed
});

// ---------------------------------------------------------------------------
// Saving: rights checked on the head, on the server, for the caller.
// ---------------------------------------------------------------------------

function fakeRepo(files: Record<string, string>, opts: { failCommit?: boolean } = {}) {
  const log: string[] = [];
  const deps: IdentityDeps = {
    loadHead: async () => ({ sha: "h1", model: await model(files) }),
    readText: async (_sha, p) => files[p],
    headSha: async () => "h1",
    async createCommit(parent, change) {
      if (opts.failCommit) throw Object.assign(new Error("protected"), { status: 403 });
      log.push(`commit on ${parent}: ${change.files.map((f) => `${f.path}${f.text === null ? " (deleted)" : ""}`).join(", ")}`);
      return { sha: "c1" };
    },
    async compareAndSwap(before, after) {
      log.push(`swap ${before} -> ${after}`);
    },
    statusOf: (e) => ((e as { status?: number }).status ?? null),
  };
  return { deps, log };
}

function fakeMachines() {
  const log: string[] = [];
  const machines: MachineClient = {
    async create(name) {
      log.push(`create ${name}`);
      return "mch_new";
    },
    async remove(id) {
      log.push(`remove ${id}`);
    },
    async mintJwt(id, seconds) {
      log.push(`mint ${id} ${seconds}`);
      return { token: "jwt", expiresAt: 1 };
    },
  };
  return { machines, log };
}

function fakeOwnership(opts: { owned?: boolean; failRegister?: boolean } = {}) {
  const log: string[] = [];
  const ownership: MachineOwnership = {
    async register(id) {
      log.push(`register ${id}`);
      if (opts.failRegister) throw new Error("duplicate machine");
    },
    async owns(id) {
      log.push(`owns ${id}`);
      return opts.owned ?? true;
    },
    async unregister(id) {
      log.push(`unregister ${id}`);
    },
  };
  return { ownership, log };
}

const etienne = { sub: "user_e", emails: [] };
const alice = { sub: "user_a", emails: ["alice@acme.test"] };
const bob = { sub: "user_b", emails: [] };
const stranger = { sub: "user_z", emails: ["z@other.test"] };
const files = { ".org/identities.yaml": IDS, ".permissions": ROOT };

test("a super-admin's change is one commit swapped on the checked head", async () => {
  const { deps, log } = fakeRepo(files);
  const out = await saveIdentityChange(deps, { change: { action: "add_user", name: "zoe", email: "zoe@acme.test", admin: false }, caller: etienne });
  assert.deepEqual(out, { ok: true, commitSha: "c1", attempts: 1 });
  assert.deepEqual(log, ["commit on h1: .org/identities.yaml", "swap h1 -> c1"]);
});

test("someone who isn't a super-admin of the repository changes nothing", async () => {
  for (const caller of [alice, bob, stranger]) {
    const { deps, log } = fakeRepo(files);
    const out = await saveIdentityChange(deps, { change: { action: "add_user", name: "zoe", email: "zoe@acme.test", admin: true }, caller });
    assert.equal(out.ok, false);
    assert.equal(!out.ok && out.status, 403);
    assert.deepEqual(log, []);
  }
});

test("a member without rights on the root doesn't see the directory", async () => {
  const m = await model({ ".org/identities.yaml": IDS, ".permissions": PRIVATE });
  assert.equal(mayReadDirectory(m, bob), false);
  assert.equal(mayReadDirectory(m, stranger), false);
  assert.equal(mayReadDirectory(m, etienne), true);
  const open = await model(files);
  assert.equal(mayReadDirectory(open, bob), true);
});

test("creating a service account creates the machine, then commits it", async () => {
  const { deps, log } = fakeRepo(files);
  const { machines, log: mlog } = fakeMachines();
  const ownership = fakeOwnership();
  const out = await createServiceAccount(deps, machines, ownership.ownership, { name: "agent-bot", owner: "etienne", caller: etienne, label: "acme/brain:agent-bot", issuer: "https://app.acme.test/api/auth" });
  assert.equal(out.ok, true);
  assert.equal(out.machineId, "mch_new");
  assert.deepEqual(mlog, ["create acme/brain:agent-bot"]);
  assert.deepEqual(ownership.log, ["register mch_new"]);
  assert.deepEqual(log, ["commit on h1: .org/identities.yaml", "swap h1 -> c1"]);
});

test("no machine is created for a refused service account, and a failed commit deletes it", async () => {
  const refused = fakeMachines();
  const ownership = fakeOwnership();
  const out = await createServiceAccount(fakeRepo(files).deps, refused.machines, ownership.ownership, { name: "agent-bot", owner: "etienne", caller: alice, label: "x" });
  assert.equal(!out.ok && out.status, 403);
  const invalid = await createServiceAccount(fakeRepo(files).deps, refused.machines, ownership.ownership, { name: "bot", owner: "etienne", caller: etienne, label: "x" });
  assert.equal(!invalid.ok && invalid.error, "invalid");
  assert.deepEqual(refused.log, []);

  const failing = fakeMachines();
  const failingOwnership = fakeOwnership();
  const out2 = await createServiceAccount(fakeRepo(files, { failCommit: true }).deps, failing.machines, failingOwnership.ownership, { name: "agent-bot", owner: "etienne", caller: etienne, label: "x" });
  assert.equal(out2.ok, false);
  assert.deepEqual(failing.log, ["create x", "remove mch_new"]);
  assert.deepEqual(failingOwnership.log, ["register mch_new", "unregister mch_new"]);
});

test("machine cleanup rolls back if ownership registration fails", async () => {
  const machines = fakeMachines();
  const ownership = fakeOwnership({ failRegister: true });
  await assert.rejects(createServiceAccount(fakeRepo(files).deps, machines.machines, ownership.ownership, { name: "agent-bot", owner: "etienne", caller: etienne, label: "x" }));
  assert.deepEqual(machines.log, ["create x", "remove mch_new"]);
  assert.deepEqual(ownership.log, ["register mch_new"]);
});

/** The digest of the preview a super-admin reviewed. */
async function reviewed(deps: IdentityDeps, name: string) {
  const r = await previewRemoval(deps, { name, caller: etienne });
  assert.ok(r.ok);
  return r.preview.digest;
}

test("removing a service account deletes its machine after the commit", async () => {
  const f = { ".org/identities.yaml": IDS.replace("owner: alice", "owner: etienne"), ".permissions": ROOT };
  const { deps, log } = fakeRepo(f);
  const { machines, log: mlog } = fakeMachines();
  const ownership = fakeOwnership();
  const out = await removeIdentity(deps, machines, ownership.ownership, { name: "agent-ci", digest: await reviewed(deps, "agent-ci"), caller: etienne });
  assert.equal(out.ok, true);
  assert.deepEqual(log, ["commit on h1: .org/identities.yaml", "swap h1 -> c1"]);
  assert.deepEqual(mlog, ["remove mch_ci"]);
  assert.deepEqual(ownership.log, ["owns mch_ci", "unregister mch_ci"]);
});

test("removeIdentity leaves the machine and ownership untouched for an unowned machine", async () => {
  const { deps } = fakeRepo(files);
  const { machines, log } = fakeMachines();
  const ownership = fakeOwnership({ owned: false });
  const out = await removeIdentity(deps, machines, ownership.ownership, { name: "agent-ci", digest: await reviewed(deps, "agent-ci"), caller: etienne });
  assert.equal(out.ok, true);
  assert.deepEqual(log, []);
  assert.deepEqual(ownership.log, ["owns mch_ci"]);
});

test("only the owner or a super-admin mints a token, with a bounded lifetime", async () => {
  const { deps } = fakeRepo(files);
  const { machines, log } = fakeMachines();
  const ownership = fakeOwnership();
  assert.deepEqual(await mintServiceToken(deps, machines, ownership.ownership, { name: "agent-ci", seconds: 3600, caller: alice }), { ok: true, token: "jwt", expiresAt: 1, name: "agent-ci" });
  assert.equal((await mintServiceToken(deps, machines, ownership.ownership, { name: "agent-ci", seconds: 900, caller: etienne })).ok, true);
  // Not the owner: same answer as an unknown account. Not in the directory: forbidden.
  const notOwner = await mintServiceToken(deps, machines, ownership.ownership, { name: "agent-ci", seconds: 3600, caller: bob });
  assert.equal(!notOwner.ok && notOwner.status, 404);
  const outsider = await mintServiceToken(deps, machines, ownership.ownership, { name: "agent-ci", seconds: 3600, caller: stranger });
  assert.equal(!outsider.ok && outsider.status, 403);
  const unknown = await mintServiceToken(deps, machines, ownership.ownership, { name: "agent-nope", seconds: 3600, caller: etienne });
  assert.equal(!unknown.ok && unknown.status, 404);
  const tooLong = await mintServiceToken(deps, machines, ownership.ownership, { name: "agent-ci", seconds: 86400, caller: alice });
  assert.equal(!tooLong.ok && tooLong.status, 422);
  // A person is never a machine to mint for.
  assert.equal((await mintServiceToken(deps, machines, ownership.ownership, { name: "alice", seconds: 3600, caller: etienne })).ok, false);
  assert.deepEqual(log, ["mint mch_ci 3600", "mint mch_ci 900"]);
});

test("mintServiceToken refuses an unowned machine without minting", async () => {
  const { deps } = fakeRepo(files);
  const { machines, log } = fakeMachines();
  const ownership = fakeOwnership({ owned: false });
  const out = await mintServiceToken(deps, machines, ownership.ownership, { name: "agent-ci", seconds: 3600, caller: etienne });
  assert.deepEqual(out, { ok: false, status: 404, error: "not_found", message: "No service account agent-ci that you own." });
  assert.deepEqual(log, []);
  assert.deepEqual(ownership.log, ["owns mch_ci"]);
});
