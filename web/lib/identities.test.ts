import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { allSeesSomething, resolve } from "./acl.ts";
import { applyChange, IdentityError, MAX_NAME, NAME_RE, parseIdentities, parseRequest, personIdFromEmail, SERVICE_PREFIX, type IdentityChange } from "./identities.ts";
import { buildModel } from "./model.ts";
import { change as serviceChange, createServiceAccount, mintServiceToken, removeIdentity, type MachineClient, type MachineOwnership } from "./service-accounts.ts";
import { mayReadDirectory, previewIdentityChange, previewRemoval, saveIdentityChange, type IdentityDeps } from "./identities-save.ts";

const LEGACY = "version: 2\n# Directory of people\nusers:\n  etienne:\n    admin: true\n    sub: user_e\n  alice:\n    email: alice@acme.test\n";
// Repository admins are granted `admin` in the root `.permissions` (ROOT): etienne here.
const IDS =
  "version: 3\nidentities:\n  etienne:\n    sub: user_e\n  alice:\n    email: alice@acme.test\n  bob:\n    sub: user_b\n  agent-ci:\n    type: service\n    owner: alice\n    sub: mch_ci\n";
const ROOT = 'version: 2\ngrants:\n  "@all": read\n  etienne: admin\n';
/** IDS with the legacy `admin: true` flag on `name`: still parsed, grants nothing. */
const withFlag = (name: string) => IDS.replace(`  ${name}:\n`, `  ${name}:\n    admin: true\n`);

// Shared with the gateway (server/crates/core/src/types.rs): an email gives the same name on both
// sides, so `asauvage2+qa@gmail.com` is `asauvage2-qa` everywhere (issue #187).
test("derives the gateway's name from any email", () => {
  const vectors = JSON.parse(readFileSync(join(import.meta.dirname, "../../server/crates/core/src/person_id_vectors.json"), "utf8")) as { cases: { email: string; name: string }[] };
  assert.ok(vectors.cases.length > 20);
  for (const { email, name } of vectors.cases) {
    const got = personIdFromEmail(email);
    assert.equal(got, name, email);
    assert.ok(NAME_RE.test(got) && got.length <= MAX_NAME && !got.startsWith(SERVICE_PREFIX), `${email} → ${got}`);
  }
  assert.equal(personIdFromEmail(null), "member");
  assert.equal(personIdFromEmail("+@acme.test", "claire"), "claire");
});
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
const apply = async (files: Record<string, string>, change: IdentityChange) => applyChange(dirFile(files), change);
const err = (code: string) => (e: unknown) => e instanceof IdentityError && e.code === code;

test("reads people and service accounts, current and legacy format", () => {
  const ids = parseIdentities(withFlag("etienne"));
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
  assert.deepEqual(legacy.org.admins, ["etienne"]);
});

test("repository admins come from `admin` on the root .permissions, by name, group or @all, never a service account", async () => {
  const root = (grants: string) => `version: 2\ngrants:\n${grants}`;
  const admins = async (grants: string, extra: Record<string, string> = {}) =>
    (await model({ ".org/identities.yaml": IDS, ".permissions": root(grants), ...extra })).org.admins;
  assert.deepEqual(await admins("  bob: admin\n"), ["bob"]);
  assert.deepEqual(await admins('  "@leads": admin\n', { ".org/groups/leads.yaml": "version: 1\nmembers: [alice, agent-ci]\n" }), ["alice"]);
  assert.deepEqual(await admins('  "@all": admin\n'), ["alice", "bob", "etienne"]);
  assert.deepEqual(await admins("  agent-ci: admin\n"), []);
  // `admin` elsewhere than the root makes no repository admin.
  assert.deepEqual(await admins('  "@all": read\n', { "dev/.permissions": "version: 2\ngrants:\n  bob: admin\n" }), []);
});

test("the legacy `admin: true` flag without a root grant makes no repository admin", async () => {
  const f = { ".org/identities.yaml": withFlag("bob"), ".permissions": ROOT };
  const m = await model(f);
  assert.equal(parseIdentities(f[".org/identities.yaml"]).find((i) => i.name === "bob")?.admin, true);
  assert.deepEqual(m.org.admins, ["etienne"]);
  assert.equal(resolve(m, "bob", "", "dir").role, "read");
  const { deps, log } = fakeRepo(f);
  const out = await saveIdentityChange(deps, { change: { action: "add_user", name: "zoe", email: "zoe@acme.test", access: "none" }, caller: bob });
  assert.equal(!out.ok && out.status, 403);
  const preview = await previewIdentityChange(deps, { change: { action: "add_user", name: "zoe", email: "zoe@acme.test", access: "none" }, caller: bob });
  assert.equal(!preview.ok && preview.status, 403);
  assert.equal(!(await previewRemoval(deps, { name: "alice", caller: bob })).ok, true);
  assert.deepEqual(log, []);
});

test("service accounts are in @all and never more than write", async () => {
  const m = await model({ ".org/identities.yaml": IDS, ".permissions": ROOT, "dev/.permissions": 'version: 2\ngrants:\n  agent-ci: admin\n' });
  assert.equal(resolve(m, "bob", "", "dir").role, "read");
  assert.equal(resolve(m, "agent-ci", "", "dir").role, "read");
  assert.equal(resolve(m, "agent-ci", "dev", "dir").role, "write");
});

test("adding a person to a legacy directory renames it, keeping comments", async () => {
  const edit = await apply({ ".org/users.yaml": LEGACY }, { action: "add_user", name: "zoe", email: "Zoe@Acme.test".toLowerCase(), access: "none" });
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
  await assert.rejects(apply(f, { action: "add_user", name: "alice", email: "a2@acme.test", access: "none" }), err("exists"));
  await assert.rejects(apply(f, { action: "add_user", name: "zoe", email: "alice@acme.test", access: "none" }), err("exists"));
  await assert.rejects(apply(f, { action: "add_user", name: "agent-zoe", email: "z@acme.test", access: "none" }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_user", name: "Zoé", email: "z@acme.test", access: "none" }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_service", name: "bot", owner: "etienne", sub: "mch_x" }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_service", name: "agent-x", owner: "agent-ci", sub: "mch_x" }), err("invalid"));
  await assert.rejects(apply(f, { action: "add_service", name: "agent-x", owner: "nobody", sub: "mch_x" }), err("invalid"));
  // No owner: allowed, written without the key.
  const noOwner = await apply(f, { action: "add_service", name: "agent-x", sub: "mch_x" });
  assert.match(noOwner.files[0].text!, /  agent-x:\n    type: service\n    sub: mch_x\n/);
  assert.equal(noOwner.message, "chore(org): add service account agent-x");
  // The last repository admin is refused by planRemoval, from the root .permissions (lib/identity-removal.test.ts).
  await assert.rejects(apply(f, { action: "remove", name: "nobody" }), err("not_found"));
  const ok = await apply(f, { action: "remove", name: "bob" });
  assert.doesNotMatch(ok.files[0].text!, /bob/);
});

test("adding a member binds their account, and refuses someone already listed", async () => {
  const iss = "https://app.test/api/auth";
  const files = {
    ".org/identities.yaml": IDS.replace("  alice:\n    email: alice@acme.test", `  alice:\n    iss: ${iss}\n    email: alice@acme.test`).replace("  bob:\n    sub: user_b", `  bob:\n    iss: ${iss}\n    sub: user_b`),
    ".permissions": ROOT,
  };
  const edit = await apply(files, { action: "add_member", name: "marie", access: "none", iss, sub: "user_m", email: "marie@acme.test" });
  const marie = parseIdentities(edit.files[0].text!).find((i) => i.name === "marie");
  assert.deepEqual(marie, { name: "marie", type: "user", admin: false, iss, sub: "user_m", email: undefined, owner: undefined });
  const add = (change: Partial<Extract<IdentityChange, { action: "add_member" }>>) => apply(files, { action: "add_member", name: "new", access: "none", iss, sub: "user_m", ...change });
  await assert.rejects(add({ name: "bob" }), err("exists")); // name taken
  await assert.rejects(add({ sub: "user_b" }), err("exists")); // account already bound to bob
  await assert.rejects(add({ email: "alice@acme.test" }), err("exists")); // recognized as alice by email
  await assert.rejects(add({ name: "agent-x" }), err("invalid"));
  assert.throws(() => parseRequest({ action: "add_member", name: "x", userId: "mch_ci" }), err("invalid"));
});

test("the same subject may be listed under different issuers", async () => {
  const files = {
    ".org/identities.yaml": "version: 3\nidentities:\n  alice:\n    iss: https://issuer-a.example\n    sub: user_same\n",
    ".permissions": ROOT,
  };
  const edit = await apply(files, { action: "add_member", name: "bob", access: "none", iss: "https://issuer-b.example", sub: "user_same" });
  assert.equal(parseIdentities(edit.files[0].text!).find((i) => i.name === "bob")?.sub, "user_same");
});

test("legacy entries without iss still block duplicate subject or email bindings", async () => {
  const files = {
    ".org/identities.yaml": "version: 3\nidentities:\n  ada:\n    sub: user_legacy\n  claire:\n    email: claire@acme.test\n",
    ".permissions": ROOT,
  };
  await assert.rejects(
    apply(files, { action: "add_member", name: "bob", access: "none", iss: "https://issuer-a.example", sub: "user_legacy" }),
    err("exists"),
  );
  await assert.rejects(
    apply(files, { action: "add_member", name: "claire2", access: "none", iss: "https://issuer-a.example", sub: "user_c", email: "claire@acme.test" }),
    err("exists"),
  );
  assert.throws(
    () => applyChange({ path: ".org/identities.yaml", text: files[".org/identities.yaml"] }, { action: "add_user", name: "ada2", email: "x@acme.io", access: "none", account: { sub: "user_legacy", iss: "https://issuer-a.example" } }),
    err("exists"),
  );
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

test("a repository admin's change is one commit swapped on the checked head", async () => {
  const { deps, log } = fakeRepo(files);
  const out = await saveIdentityChange(deps, { change: { action: "add_user", name: "zoe", email: "zoe@acme.test", access: "none" }, caller: etienne });
  assert.deepEqual(out, { ok: true, commitSha: "c1", attempts: 1 });
  assert.deepEqual(log, ["commit on h1: .org/identities.yaml", "swap h1 -> c1"]);
});

test("someone who isn't a repository admin changes nothing", async () => {
  for (const caller of [alice, bob, stranger]) {
    const { deps, log } = fakeRepo(files);
    const out = await saveIdentityChange(deps, { change: { action: "add_user", name: "zoe", email: "zoe@acme.test", access: "admin" }, caller });
    assert.equal(out.ok, false);
    assert.equal(!out.ok && out.status, 403);
    const invited = await saveIdentityChange(deps, { change: { action: "add_users", people: [{ name: "zoe", email: "zoe@acme.test" }], access: "admin" }, caller });
    assert.equal(!invited.ok && invited.status, 403);
    assert.deepEqual(log, []);
  }
});

test("identity saves reject a caller with the same subject from another issuer", async () => {
  const issuerFiles = {
    ".org/identities.yaml": IDS.replace("  etienne:\n    sub: user_e", "  etienne:\n    iss: https://issuer-a.example/\n    sub: user_e"),
    ".permissions": ROOT,
  };
  const caller = { sub: "user_e", emails: [], iss: "https://issuer-b.example" };
  const m = await model(issuerFiles);
  assert.equal(mayReadDirectory(m, caller), false);
  const out = await previewIdentityChange(fakeRepo(issuerFiles).deps, { change: { action: "add_user", name: "zoe", email: "zoe@acme.test", access: "none" }, caller });
  assert.equal(!out.ok && out.status, 403);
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

/** The digest of the preview a repository admin reviewed. */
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

test("only the owner or a repository admin mints a token, with a bounded lifetime", async () => {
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

// ---------------------------------------------------------------------------
// Review: what is committed is what was shown.
// ---------------------------------------------------------------------------

const zoe = { action: "add_user" as const, name: "zoe", email: "zoe@acme.test", access: "none" as const };

test("a preview shows the commit to repository admins only, and writes nothing", async () => {
  for (const caller of [alice, bob, stranger]) {
    const out = await previewIdentityChange(fakeRepo(files).deps, { change: zoe, caller });
    assert.equal(!out.ok && out.status, 403);
    assert.ok(!JSON.stringify(out).includes("etienne"), "no directory contents");
  }
  const { deps, log } = fakeRepo(files);
  const out = await previewIdentityChange(deps, { change: zoe, caller: etienne });
  assert.ok(out.ok);
  assert.deepEqual(out.preview.files[0].lines.filter((l) => l.kind === "add").map((l) => l.text.trim()), ["zoe:", "email: zoe@acme.test"]);
  assert.match(out.preview.message, /^chore\(org\): add zoe/);
  assert.deepEqual(log, []);
});

test("a reviewed change is committed, one that would differ by now is not", async () => {
  const seen = await previewIdentityChange(fakeRepo(files).deps, { change: zoe, caller: etienne });
  assert.ok(seen.ok);
  const same = fakeRepo(files);
  assert.equal((await saveIdentityChange(same.deps, { change: zoe, caller: etienne, digest: seen.preview.digest })).ok, true);

  const moved = fakeRepo({ ...files, ".org/identities.yaml": `${IDS}  max:\n    email: max@acme.test\n` });
  const other = fakeRepo(files);
  for (const [repo, change] of [[moved, zoe], [other, { ...zoe, access: "admin" as const }]] as const) {
    const out = await saveIdentityChange(repo.deps, { change, caller: etienne, digest: seen.preview.digest });
    assert.equal(!out.ok && out.error, "changed");
    assert.deepEqual(repo.log, []);
  }
});

test("a service account is reviewed before its machine exists, then committed with the real id", async () => {
  const req = { name: "agent-bot", owner: "etienne" };
  const seen = await previewIdentityChange(fakeRepo(files).deps, { change: serviceChange(req, ""), caller: etienne });
  assert.ok(seen.ok);
  assert.match(JSON.stringify(seen.preview.files), /sub: mch_assigned-on-commit/);
  const { deps, log } = fakeRepo(files);
  const written: string[] = [];
  const spy = { ...deps, createCommit: (p: string, c: Parameters<typeof deps.createCommit>[1]) => (written.push(c.files[0].text!), deps.createCommit(p, c)) };
  const out = await createServiceAccount(spy, fakeMachines().machines, fakeOwnership().ownership, { ...req, caller: etienne, label: "x", digest: seen.preview.digest });
  assert.equal(out.ok, true);
  assert.match(written[0], /sub: mch_new/);
  assert.equal(log.length, 2);

  const machines = fakeMachines();
  const stale = await createServiceAccount(fakeRepo(files).deps, machines.machines, fakeOwnership().ownership, { ...req, caller: etienne, label: "x", digest: "0".repeat(64) });
  assert.equal(!stale.ok && stale.error, "changed");
  assert.deepEqual(machines.log, ["create x", "remove mch_new"]);
});

test("several people are added in one commit, or none of them", async () => {
  const people = [{ name: "zoe", email: "Zoe@acme.test" }, { name: "max", email: "max@acme.test" }];
  const request = parseRequest({ action: "add_users", people });
  assert.deepEqual(request, { action: "add_users", people: [{ name: "zoe", email: "zoe@acme.test" }, people[1]], access: "none" });
  const edit = await apply({ ".org/identities.yaml": IDS }, request as IdentityChange);
  assert.equal(edit.files.length, 1);
  assert.deepEqual(parseIdentities(edit.files[0].text!).slice(-2).map((i) => [i.name, i.admin]), [["zoe", false], ["max", false]]);
  assert.match(edit.message, /^chore\(org\): add 2 people to .*\n\n- zoe\n- max$/);
  const legacy = await apply({ ".org/users.yaml": LEGACY }, request as IdentityChange);
  assert.deepEqual(legacy.files.map((f) => [f.path, f.text === null]), [[".org/identities.yaml", false], [".org/users.yaml", true]]);
  await assert.rejects(apply({ ".org/identities.yaml": IDS }, { action: "add_users", people: [people[1], { name: "max", email: "m2@acme.test" }], access: "none" }), err("exists"));
  for (const bad of [[], "x", [null], Array(51).fill(people[1])]) assert.throws(() => parseRequest({ action: "add_users", people: bad }), err("invalid"));
});

test("invited people get an access level on the root; a legacy `admin: true` means admin", async () => {
  const people = [{ name: "zoe", email: "zoe@acme.test" }, { name: "max", email: "max@acme.test" }];
  for (const admin of ["yes", 1, null] as unknown[]) assert.equal((parseRequest({ action: "add_users", people, admin }) as { access: string }).access, "none");
  assert.equal((parseRequest({ action: "add_users", people, admin: true }) as { access: string }).access, "admin");
  for (const access of ["read", "write", "admin", "none"]) assert.equal((parseRequest({ action: "add_users", people, access }) as { access: string }).access, access);
  for (const access of ["owner", 1, null]) assert.throws(() => parseRequest({ action: "add_users", people, access }), err("invalid"));
  const request = parseRequest({ action: "add_users", people, access: "admin" });
  // The directory never says who is admin: no `admin:` key is written.
  const edit = await apply({ ".org/identities.yaml": IDS }, request as IdentityChange);
  assert.deepEqual(parseIdentities(edit.files[0].text!).slice(-2).map((i) => [i.name, i.admin]), [["zoe", false], ["max", false]]);
  assert.doesNotMatch(edit.files[0].text!, /admin/);
  assert.match(edit.message, /^chore\(org\): add 2 people to \.org\/identities\.yaml as repository admins\n/);
});

/** Files of a commit, as written. */
function committedFiles(files: Record<string, string>) {
  const repo = fakeRepo(files);
  const written: { path: string; text: string | null }[] = [];
  const deps: IdentityDeps = { ...repo.deps, createCommit: (p, c) => (written.push(...c.files), repo.deps.createCommit(p, c)) };
  return { deps, log: repo.log, written };
}

test("adding repository admins is one commit: their directory entries, and `admin` on the root .permissions", async () => {
  const people = [{ name: "zoe", email: "zoe@acme.test" }, { name: "max", email: "max@acme.test" }];
  const changes: IdentityChange[] = [
    { action: "add_users", people, access: "admin" },
    { action: "add_user", name: "zoe", email: "zoe@acme.test", access: "admin" },
    { action: "add_member", name: "zoe", access: "admin", iss: "https://app.test/api/auth", sub: "user_zz" },
  ];
  for (const change of changes) {
    const names = change.action === "add_users" ? ["zoe", "max"] : ["zoe"];
    const seen = await previewIdentityChange(fakeRepo(files).deps, { change, caller: etienne });
    assert.ok(seen.ok);
    assert.deepEqual(seen.preview.files.map((f) => f.path), [".org/identities.yaml", ".permissions"]);
    const added = (i: number) => seen.preview.files[i].lines.filter((l) => l.kind === "add").map((l) => l.text.trim());
    assert.ok(!added(0).some((l) => l.startsWith("admin")), "no admin key in the directory");
    assert.deepEqual(added(1), names.map((n) => `"${n}": admin`));

    const { deps, log, written } = committedFiles(files);
    assert.equal((await saveIdentityChange(deps, { change, caller: etienne, digest: seen.preview.digest })).ok, true);
    assert.deepEqual(log, ["commit on h1: .org/identities.yaml, .permissions", "swap h1 -> c1"]);
    const after = { ...files, ...Object.fromEntries(written.map((f) => [f.path, f.text!])) };
    assert.doesNotMatch(after[".org/identities.yaml"], /admin/);
    assert.equal(after[".permissions"], ROOT + names.map((n) => `  "${n}": admin\n`).join(""));
    assert.deepEqual((await model(after)).org.admins, ["etienne", ...names].sort());

    // What was reviewed is checked again: a root that changed since is refused.
    const moved = fakeRepo({ ...files, ".permissions": ROOT.replace("read", "write") });
    const stale = await saveIdentityChange(moved.deps, { change, caller: etienne, digest: seen.preview.digest });
    assert.equal(!stale.ok && stale.error, "changed");
    assert.deepEqual(moved.log, []);
  }
});

test("without admin, a change touches the directory alone", async () => {
  const seen = await previewIdentityChange(fakeRepo(files).deps, { change: { action: "add_users", people: [{ name: "zoe", email: "zoe@acme.test" }], access: "none" }, caller: etienne });
  assert.ok(seen.ok);
  assert.deepEqual(seen.preview.files.map((f) => f.path), [".org/identities.yaml"]);
});

test("the preview of a change to a legacy directory shows that the old file goes away", async () => {
  const legacy = { ".org/users.yaml": LEGACY, ".permissions": ROOT };
  const seen = await previewIdentityChange(fakeRepo(legacy).deps, { change: zoe, caller: etienne });
  assert.ok(seen.ok);
  assert.deepEqual(seen.preview.files.map((f) => [f.from, f.path]), [[".org/users.yaml", ".org/identities.yaml"]]);
  assert.match(seen.preview.message, /Rename .org\/users.yaml to .org\/identities.yaml/);
});

test("a newly listed person sees something only where @all is granted a right", async () => {
  assert.equal(allSeesSomething(await model({ ".org/identities.yaml": IDS, ".permissions": ROOT })), true);
  assert.equal(allSeesSomething(await model({ ".org/identities.yaml": IDS, ".permissions": PRIVATE })), false);
});

test("an account in the request is never read; a server-found one is written as sub, without the email", () => {
  const req = parseRequest({ action: "add_users", people: [{ name: "dana", email: "dana@acme.io", account: { sub: "user_forged" } }] });
  assert.deepEqual(req, { action: "add_users", people: [{ name: "dana", email: "dana@acme.io" }], access: "none" });
  const one = parseRequest({ action: "add_user", name: "dana", email: "dana@acme.io", account: { sub: "user_forged" } });
  assert.equal((one as { account?: unknown }).account, undefined);
  const dir = { path: ".org/identities.yaml", text: "version: 3\nidentities:\n  ada:\n    sub: user_ad\n" };
  const edit = applyChange(dir, { action: "add_user", name: "dana", email: "dana@acme.io", access: "none", account: { sub: "user_da", iss: "https://app.test/api/auth" } });
  assert.match(edit.files[0].text!, /  dana:\n    iss: https:\/\/app.test\/api\/auth\n    sub: user_da\n/);
  assert.doesNotMatch(edit.files[0].text!, /dana@acme.io/);
  // The same account can't be named twice.
  assert.throws(() => applyChange(dir, { action: "add_user", name: "ada2", email: "x@acme.io", access: "none", account: { sub: "user_ad" } }), /already in the directory/);
});

test("view or edit access on the root is one grant each, and makes no repository admin", async () => {
  const people = [{ name: "zoe", email: "zoe@acme.test" }, { name: "max", email: "max@acme.test" }];
  for (const access of ["read", "write"] as const) {
    const change: IdentityChange = { action: "add_users", people, access };
    const seen = await previewIdentityChange(fakeRepo(files).deps, { change, caller: etienne });
    assert.ok(seen.ok);
    assert.deepEqual(seen.preview.files.map((f) => f.path), [".org/identities.yaml", ".permissions"]);
    const { deps, written } = committedFiles(files);
    assert.equal((await saveIdentityChange(deps, { change, caller: etienne, digest: seen.preview.digest })).ok, true);
    const after = { ...files, ...Object.fromEntries(written.map((f) => [f.path, f.text!])) };
    assert.equal(after[".permissions"], ROOT + people.map((p) => `  "${p.name}": ${access}\n`).join(""));
    assert.deepEqual((await model(after)).org.admins, ["etienne"]);
    assert.match(written.length ? seen.preview.message : "", new RegExp(`with ${access === "read" ? "view" : "edit"} access to the root folder`));
  }
});

test("linking binds an entry without an account, and never moves one to another account", async () => {
  const iss = "https://app.test/api/auth";
  const files = { ".org/identities.yaml": IDS, ".permissions": ROOT };
  const link = (change: Partial<Extract<IdentityChange, { action: "link_member" }>>) => apply(files, { action: "link_member", name: "alice", sub: "user_a", iss, email: "alice@acme.test", ...change });
  const edit = await link({});
  assert.deepEqual(parseIdentities(edit.files[0].text!).find((i) => i.name === "alice"), { name: "alice", type: "user", admin: false, iss, sub: "user_a", email: undefined, owner: undefined });
  assert.equal(edit.files.length, 1); // no access changes
  await assert.rejects(link({ name: "bob" }), err("exists")); // already linked
  await assert.rejects(link({ sub: "user_b" }), err("exists")); // that account is bob
  await assert.rejects(link({ name: "nobody" }), err("not_found"));
  assert.throws(() => parseRequest({ action: "link_member", name: "alice", userId: "mch_ci" }), err("invalid"));
});

test("only repository admins link accounts, and not their own entry to someone else", async () => {
  const files = { ".org/identities.yaml": "version: 3\nidentities:\n  etienne:\n    email: etienne@acme.test\n  alice:\n    email: alice@acme.test\n  bob:\n    sub: user_b\n", ".permissions": ROOT };
  let wrote = 0;
  const deps = {
    loadHead: async () => ({ sha: "a".repeat(40), model: await model(files) }),
    readText: async (_: string, p: string) => (files as Record<string, string>)[p],
    headSha: async () => "a".repeat(40),
    createCommit: async () => (wrote++, { sha: "b".repeat(40) }),
    compareAndSwap: async () => {},
    statusOf: () => null,
  } as IdentityDeps;
  const change = { action: "link_member" as const, name: "alice", sub: "user_a" };
  const bob = { sub: "user_b", emails: [] };
  const stranger = { sub: "user_x", emails: [] };
  for (const caller of [bob, stranger]) {
    const preview = await previewIdentityChange(deps, { change, caller });
    assert.equal(!preview.ok && preview.status, 403);
    assert.ok(!("preview" in preview)); // the diff is repository content
    const saved = await saveIdentityChange(deps, { change, caller });
    assert.equal(!saved.ok && saved.status, 403);
  }
  const etienne = { sub: "user_e", emails: ["etienne@acme.test"] };
  const own = await saveIdentityChange(deps, { change: { ...change, name: "etienne" }, caller: etienne });
  assert.equal(!own.ok && own.status, 422);
  assert.equal(wrote, 0);
  assert.equal((await saveIdentityChange(deps, { change, caller: etienne })).ok, true);
  assert.equal(wrote, 1);
});
