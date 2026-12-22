import { test } from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import type { IdentityReadDeps } from "./identities-save.ts";
import {
  createClientSecret,
  exchangeClientCredentials,
  hashSecret,
  listClientSecrets,
  MAX_SECRETS,
  parseTokenRequest,
  revokeClientSecret,
  type ClientSecretStore,
  type ExchangeDeps,
} from "./client-credentials.ts";
import type { MachineOwnership } from "./service-accounts.ts";
import { memoryStore } from "./testing/memory-store.ts";

const IDS =
  "version: 3\nidentities:\n  etienne:\n    sub: user_e\n  alice:\n    sub: user_a\n  bob:\n    sub: user_b\n  agent-ci:\n    type: service\n    owner: alice\n    sub: mch_ci\n";
// etienne is the repository admin: admin on the root folder.
const ROOT = 'version: 2\ngrants:\n  "@all": read\n  etienne: admin\n';

function repoDeps(files: Record<string, string>): IdentityReadDeps {
  return {
    loadHead: async () => ({
      sha: "h1",
      model: await buildModel([{ path: ".org", type: "dir" }, ...Object.keys(files).map((p) => ({ path: p, type: "file" as const }))], async (p) => files[p]),
    }),
    readText: async (_sha, p) => files[p],
    statusOf: (e) => ((e as { status?: number }).status ?? null),
  };
}

const files = { ".org/identities.yaml": IDS, ".permissions": ROOT };
const etienne = { sub: "user_e", emails: [] };
const alice = { sub: "user_a", emails: [] };
const bob = { sub: "user_b", emails: [] };
const WS = "ws-1";
const REPO = "repo-1";

/** A store with `agent-ci` (mch_ci) bound to REPO, plus the per-repository views the routes build. */
function setup() {
  const store = memoryStore();
  store.state.installations.push({ installationId: 7, workspaceId: WS, status: "active" } as never);
  store.state.repos.push({ id: REPO, workspaceId: WS, installationId: 7, githubRepo: "acme/brain", githubRepoId: 1, defaultBranch: "main", private: true, enabled: true });
  void store.registerServiceAccount({ machineId: "mch_ci", workspaceId: WS, repoId: REPO });
  const key = { workspaceId: WS, repoId: REPO };
  const ownership: MachineOwnership = {
    register: (machineId) => store.registerServiceAccount({ ...key, machineId }),
    owns: (machineId) => store.ownsServiceAccount({ ...key, machineId }),
    unregister: (machineId) => store.unregisterServiceAccount({ ...key, machineId }),
  };
  const secrets: ClientSecretStore = {
    clientId: (machineId) => store.serviceAccountClientId({ ...key, machineId }),
    list: (machineId) => store.listClientSecrets({ ...key, machineId }),
    add: (input) => store.addClientSecret({ ...key, ...input }),
    revoke: (machineId, secretId) => store.revokeClientSecret({ ...key, machineId, secretId }),
  };
  return { store, ownership, secrets };
}

function exchangeDeps(store: ReturnType<typeof memoryStore>, dirFiles: Record<string, string> = files) {
  const minted: string[] = [];
  const secretIds: string[] = [];
  const deps: ExchangeDeps = {
    lookup: (id) => store.findClientCredential(id),
    serviceAccount: async (_, machineId) => {
      const { model } = await repoDeps(dirFiles).loadHead();
      return { declared: !!model.org.directory?.some(entry => entry.type === "service" && entry.sub === machineId), upstream_head: "a".repeat(40) };
    },
    machines: {
      async mintJwt(machineId, seconds, secretId) {
        minted.push(`${machineId} ${seconds}`);
        if (secretId) secretIds.push(secretId);
        return { token: `jwt-${machineId}`, expiresAt: 0 };
      },
    },
    touch: (id) => store.touchClientSecret(id),
    revokeAccount: (record) => store.unregisterServiceAccount({ machineId: record.machineId, workspaceId: record.repo.workspaceId, repoId: record.repo.id }),
  };
  return { deps, minted, secretIds };
}

test("the owner creates a secret: shown once, stored as a hash, listed without it", async () => {
  const { store, ownership, secrets } = setup();
  const out = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "github-actions", caller: alice });
  assert.equal(out.ok, true);
  if (!out.ok) return;
  assert.match(out.clientId, /^gfc_[a-f0-9]{32}$/);
  assert.match(out.secret, /^gfcs_[A-Za-z0-9_-]{43}$/);
  assert.equal(out.info.createdBy, "alice");
  assert.equal(store.state.clientSecrets[0].secretHash, hashSecret(out.secret));
  assert.ok(!JSON.stringify(store.state.clientSecrets).includes(out.secret));

  const listed = await listClientSecrets(repoDeps(files), ownership, secrets, { account: "agent-ci", caller: etienne });
  assert.ok(listed.ok);
  assert.ok(listed.ok && !JSON.stringify(listed).includes(out.secret) && !JSON.stringify(listed).includes(hashSecret(out.secret)));
  assert.deepEqual(listed.ok && listed.secrets.map((s) => s.name), ["github-actions"]);
});

test("a member without rights gets the same not-found as for a missing account, and nothing changes", async () => {
  const { store, ownership, secrets } = setup();
  for (const account of ["agent-ci", "agent-missing"]) {
    const created = await createClientSecret(repoDeps(files), ownership, secrets, { account, name: "x", caller: bob });
    const listed = await listClientSecrets(repoDeps(files), ownership, secrets, { account, caller: bob });
    const revoked = await revokeClientSecret(repoDeps(files), ownership, secrets, { account, secretId: "s", caller: bob });
    for (const r of [created, listed, revoked]) assert.deepEqual(r.ok ? null : [r.status, r.error], [404, "not_found"]);
  }
  // The legacy `admin: true` flag grants nothing without `admin` on the root folder.
  const flagged = { ...files, ".org/identities.yaml": IDS.replace("  bob:\n", "  bob:\n    admin: true\n") };
  const legacy = await listClientSecrets(repoDeps(flagged), ownership, secrets, { account: "agent-ci", caller: bob });
  assert.deepEqual(legacy.ok ? null : [legacy.status, legacy.error], [404, "not_found"]);
  assert.equal(store.state.clientSecrets.length, 0);
});

test("a machine bound to another repository is treated as missing", async () => {
  const { store, secrets } = setup();
  const elsewhere: MachineOwnership = { register: async () => {}, owns: async () => false, unregister: async () => {} };
  const out = await createClientSecret(repoDeps(files), elsewhere, secrets, { account: "agent-ci", name: "x", caller: etienne });
  assert.deepEqual(out.ok ? null : out.status, 404);
  assert.equal(store.state.clientSecrets.length, 0);
});

test("a sixth secret is refused; revoking one frees a slot", async () => {
  const { ownership, secrets, store } = setup();
  for (let i = 0; i < MAX_SECRETS; i++) assert.ok((await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: `s${i}`, caller: alice })).ok);
  const sixth = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "s5", caller: alice });
  assert.deepEqual(sixth.ok ? null : [sixth.status, sixth.error], [409, "limit"]);
  const first = store.state.clientSecrets[0].id;
  assert.deepEqual(await revokeClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", secretId: first, caller: etienne }), { ok: true });
  assert.ok((await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "s5", caller: alice })).ok);
});

test("an invalid secret name is refused", async () => {
  const { ownership, secrets } = setup();
  for (const name of ["", "  ", "x".repeat(81), "a\nb", 3]) {
    const out = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name, caller: alice });
    assert.deepEqual(out.ok ? null : out.error, "invalid");
  }
});

test("removing the service account deletes its secrets", async () => {
  const { ownership, secrets, store } = setup();
  await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "ci", caller: alice });
  await ownership.unregister("mch_ci");
  assert.equal(store.state.clientSecrets.length, 0);
});

test("a valid secret is exchanged for a machine token, and its last use is recorded", async () => {
  const { ownership, secrets, store } = setup();
  const made = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "ci", caller: alice });
  assert.ok(made.ok);
  if (!made.ok) return;
  const { deps, minted, secretIds } = exchangeDeps(store);
  const out = await exchangeClientCredentials(deps, { clientId: made.clientId, clientSecret: made.secret, expiresIn: 3600 });
  assert.deepEqual(out, { ok: true, accessToken: "jwt-mch_ci", expiresIn: 3600 });
  assert.deepEqual(minted, ["mch_ci 3600"]);
  assert.deepEqual(secretIds, [store.state.clientSecrets[0].id]);
  assert.ok(store.state.clientSecrets[0].lastUsedAt);
});

test("Git removal purges old secrets and re-adding the name cannot resurrect them", async () => {
  const { ownership, secrets, store } = setup();
  const made = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "ci", caller: alice });
  assert.ok(made.ok);
  if (!made.ok) return;
  const removed = { ".org/identities.yaml": IDS.replace(/  agent-ci:[\s\S]*$/, ""), ".permissions": ROOT };
  const { deps } = exchangeDeps(store, removed);
  assert.deepEqual(await exchangeClientCredentials(deps, { clientId: made.clientId, clientSecret: made.secret, expiresIn: 3600 }), { ok: false, status: 401, error: "invalid_client" });
  assert.equal(store.state.clientSecrets.length, 0);
  assert.equal(store.state.serviceAccounts.length, 0);
  await store.registerServiceAccount({ machineId: "mch_ci", workspaceId: WS, repoId: REPO });
  assert.equal(await store.findClientCredential(made.clientId), null);
  assert.equal((await exchangeClientCredentials(deps, { clientId: made.clientId, clientSecret: made.secret, expiresIn: 3600 })).status, 401);
});

test("every refusal is the same invalid_client, without minting a token", async () => {
  const { ownership, secrets, store } = setup();
  const made = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "ci", caller: alice });
  const other = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "other", caller: alice });
  assert.ok(made.ok && other.ok);
  if (!made.ok || !other.ok) return;
  await revokeClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", secretId: other.info.id, caller: alice });

  const removed = { ".org/identities.yaml": IDS.replace(/  agent-ci:[\s\S]*$/, ""), ".permissions": ROOT };
  const cases: [string, Record<string, string>, string, string][] = [
    ["unknown client", files, "gfc_" + "0".repeat(32), made.secret],
    ["wrong secret", files, made.clientId, "gfcs_" + "A".repeat(43)],
    ["revoked secret", files, made.clientId, other.secret],
    ["malformed secret", files, made.clientId, "nope"],
    ["account removed from the directory", removed, made.clientId, made.secret],
  ];
  for (const [label, dir, clientId, clientSecret] of cases) {
    const { deps, minted } = exchangeDeps(store, dir);
    const out = await exchangeClientCredentials(deps, { clientId, clientSecret, expiresIn: 3600 });
    assert.deepEqual(out, { ok: false, status: 401, error: "invalid_client" }, label);
    assert.deepEqual(minted, [], label);
  }

  // A disabled repository: the client ID no longer resolves.
  store.state.repos[0].enabled = false;
  const { deps, minted } = exchangeDeps(store);
  assert.deepEqual(await exchangeClientCredentials(deps, { clientId: made.clientId, clientSecret: made.secret, expiresIn: 900 }), { ok: false, status: 401, error: "invalid_client" });
  assert.deepEqual(minted, []);
});

test("token requests: Basic or body credentials, client_credentials only, 15 min or 1 h", () => {
  const basic = "Basic " + Buffer.from("gfc_1:gfcs_s").toString("base64");
  assert.deepEqual(parseTokenRequest(basic, "grant_type=client_credentials"), { ok: true, req: { clientId: "gfc_1", clientSecret: "gfcs_s", expiresIn: 3600 } });
  assert.deepEqual(parseTokenRequest(null, "grant_type=client_credentials&client_id=gfc_1&client_secret=gfcs_s&expires_in=900"), {
    ok: true,
    req: { clientId: "gfc_1", clientSecret: "gfcs_s", expiresIn: 900 },
  });
  assert.deepEqual(parseTokenRequest(null, "grant_type=password&client_id=a&client_secret=b"), { ok: false, status: 400, error: "unsupported_grant_type" });
  assert.deepEqual(parseTokenRequest(null, "client_id=a&client_secret=b"), { ok: false, status: 400, error: "invalid_request" });
  assert.deepEqual(parseTokenRequest(null, "grant_type=client_credentials&client_id=a&client_secret=b&expires_in=86400"), { ok: false, status: 400, error: "invalid_request" });
  assert.deepEqual(parseTokenRequest(basic, "grant_type=client_credentials&client_secret=b"), { ok: false, status: 400, error: "invalid_request" });
  assert.deepEqual(parseTokenRequest(null, "grant_type=client_credentials&client_id=a"), { ok: false, status: 401, error: "invalid_client" });
});

test("uncertain gateway replies never revoke or mint client credentials", async () => {
  const { ownership, secrets, store } = setup();
  const made = await createClientSecret(repoDeps(files), ownership, secrets, { account: "agent-ci", name: "ci", caller: alice });
  assert.ok(made.ok);
  const { deps, minted } = exchangeDeps(store);
  let revoked = 0;
  deps.revokeAccount = async () => { revoked++; };
  for (const result of [{ declared: false, upstream_head: null }, { declared: false, upstream_head: "unknown" },
    { upstream_head: "a".repeat(40) }, { declared: true, upstream_head: null }, null, undefined]) {
    const serviceAccount = result === undefined ? undefined : async () => {
      if (!result) throw new Error("gateway unavailable");
      return result;
    };
    const out = await exchangeClientCredentials({ ...deps, serviceAccount } as ExchangeDeps, { clientId: made.clientId, clientSecret: made.secret, expiresIn: 3600 });
    assert.equal(revoked, 0);
    assert.deepEqual(out, { ok: false, status: 503, error: "temporarily_unavailable" });
    assert.deepEqual(minted, []);
  }
});
