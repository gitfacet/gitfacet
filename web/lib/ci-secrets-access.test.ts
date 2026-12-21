import test from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { declaredSecrets, humanFolderAdmin, StaleCiPublicKeyError, validSecretName } from "./ci-secret-policy.ts";
import { handleSecretsDelete, handleSecretsGet, handleSecretsPublicKey, handleSecretsPut, type SecretServiceDeps } from "./ci-secrets-service.ts";

async function fixture(folder = "app/prod", secrets = "") {
  const rootPermissions = "version: 2\ngrants:\n  alice: admin\n";
  const folderPermissions = `version: 2\ninherit: false\ngrants:\n  alice: admin\nsecrets:\n  ci: [${secrets}]\n`;
  return buildModel([
    { path: ".permissions", type: "file" },
    { path: ".org/identities.yaml", type: "file" },
    { path: `${folder}/.permissions`, type: "file" },
  ], async (path) => path === ".permissions" ? rootPermissions : path === ".org/identities.yaml" ? "version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n  agent-ci:\n    type: service\n    sub: mch_ci\n" : folderPermissions);
}

test("closed folder human admins can declare an initially empty CI secret set", async () => {
  const model = await fixture();
  assert.equal(model.perms["app/prod"]?.folder.inherit, false);
  assert.deepEqual(model.perms["app/prod"]?.folder.secrets_ci, []);
});

test("service identities and inherited or root folders are refused", async () => {
  const model = await fixture("app/prod", "TOKEN");
  assert.equal(model.perms["app/prod"]?.folder.inherit, false);
  assert.equal(model.perms.missing, undefined);
  assert.equal(validSecretName("TOKEN"), true);
  assert.equal(validSecretName("GITHUB_TOKEN"), false);
  assert.equal(validSecretName("plaintext"), false);
});

test("humanFolderAdmin requires a named human admin on a closed folder", async () => {
  const model = await fixture("app/prod", "TOKEN");
  const alice = { sub: "user_alice", emails: [], iss: "" };
  const service = { sub: "mch_ci", emails: [], iss: "" };
  assert.equal(humanFolderAdmin(model, "app/prod", alice), true);
  assert.deepEqual(declaredSecrets(model, "app/prod"), ["TOKEN"]);
  assert.equal(humanFolderAdmin(model, "app/prod", service), false);
  assert.equal(humanFolderAdmin(model, "", alice), false);
  assert.equal(humanFolderAdmin(model, "missing", alice), false);
  assert.equal(humanFolderAdmin(model, "app/prod", { sub: "unknown", emails: [], iss: "" }), false);
});

test("injectable secret handlers keep missing runners and refusals opaque", async () => {
  let githubCalls = 0;
  const context = { folder: "app/prod", names: ["TOKEN"], target: {}, repoId: "repo" };
  const deps: SecretServiceDeps = {
    authorize: async (folder) => folder === "app/prod" ? context : null,
    runner: {
      provision: async () => { githubCalls += 1; },
      publicKey: async () => ({ key_id: "key-1", public_key: "key" }),
      list: async () => { const error = new Error("missing"); error.name = "RunnerRepoNotFoundError"; throw error; },
      put: async () => { githubCalls += 1; },
      remove: async () => { githubCalls += 1; },
    },
    commit: async () => {},
    checkOrigin: () => true,
  };
  const listed = await handleSecretsGet(new Request("https://web.test/api?folder=app%2Fprod"), deps);
  assert.equal(listed.status, 200);
  assert.deepEqual((await listed.json()).secrets, [{ name: "TOKEN", configured: false }]);
  const denied = await handleSecretsGet(new Request("https://web.test/api?folder=hidden"), deps);
  assert.equal(denied.status, 404);
  assert.equal(githubCalls, 0);
  const plaintext = await handleSecretsPut(new Request("https://web.test/api", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "TOKEN", key_id: "key-1", encrypted_value: "cipher", value: "plaintext" }) }), deps);
  assert.equal(plaintext.status, 400);
  const badOrigin = await handleSecretsDelete(new Request("https://web.test/api", { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "TOKEN" }) }), { ...deps, checkOrigin: () => false });
  assert.equal(badOrigin.status, 403);

  const stalePreCheck = await handleSecretsPut(new Request("https://web.test/api", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "TOKEN", key_id: "old-key", encrypted_value: "cipher" }) }), deps);
  assert.equal(stalePreCheck.status, 409);

  const staleRace = await handleSecretsPut(new Request("https://web.test/api", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "TOKEN", key_id: "key-1", encrypted_value: "cipher" }) }), {
    ...deps,
    runner: { ...deps.runner, put: async () => { throw new StaleCiPublicKeyError(); } },
  });
  assert.equal(staleRace.status, 409);

  const beforeDeniedKey = githubCalls;
  const deniedKey = await handleSecretsPublicKey(new Request("https://web.test/api/public-key?folder=hidden"), null, deps);
  assert.equal(deniedKey.status, 404);
  assert.equal(githubCalls, beforeDeniedKey);

  const fullNames = Array.from({ length: 100 }, (_, i) => `KEY_${i}`);
  const quotaExceeded = await handleSecretsPut(new Request("https://web.test/api", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "KEY_100", key_id: "key-1", encrypted_value: "cipher" }) }), {
    ...deps,
    authorize: async () => ({ ...context, names: fullNames }),
  });
  assert.equal(quotaExceeded.status, 422);

  let reconciled = 0;
  const failedCommit = await handleSecretsPut(new Request("https://web.test/api", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "NEW_KEY", key_id: "key-1", encrypted_value: "cipher" }) }), {
    ...deps,
    commit: async () => { throw new Error("lease lost"); },
    reconcile: async () => { reconciled += 1; },
  });
  assert.equal(failedCommit.status, 503);
  assert.equal(reconciled, 1);
});

test("humanFolderAdmin authorization blocks service accounts and non-admins across every secret handler with zero GitHub calls", async () => {
  const model = await fixture("app/prod", "TOKEN");
  for (const caller of [
    { sub: "mch_ci", emails: [], iss: "" },
    { sub: "unknown", emails: [], iss: "" },
  ]) {
    let githubCalls = 0;
    const authorize = async (folder: string) => humanFolderAdmin(model, folder, caller)
      ? { folder, names: declaredSecrets(model, folder), target: {}, repoId: "repo" }
      : null;
    const deps: SecretServiceDeps = {
      authorize,
      runner: {
        provision: async () => { githubCalls += 1; },
        publicKey: async () => { githubCalls += 1; return { key_id: "k", public_key: "p" }; },
        list: async () => { githubCalls += 1; return ["TOKEN"]; },
        put: async () => { githubCalls += 1; },
        remove: async () => { githubCalls += 1; },
      },
      commit: async () => { githubCalls += 1; },
      checkOrigin: () => true,
    };
    const getRes = await handleSecretsGet(new Request("https://web.test/api?folder=app%2Fprod"), deps);
    const keyRes = await handleSecretsPublicKey(new Request("https://web.test/api/public-key?folder=app%2Fprod"), await authorize("app/prod"), deps);
    const putRes = await handleSecretsPut(new Request("https://web.test/api", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "TOKEN", key_id: "k", encrypted_value: "cipher" }) }), deps);
    const delRes = await handleSecretsDelete(new Request("https://web.test/api", { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", name: "TOKEN" }) }), deps);
    assert.equal(getRes.status, 404);
    assert.equal(keyRes.status, 404);
    assert.equal(putRes.status, 404);
    assert.equal(delRes.status, 404);
    assert.equal(githubCalls, 0);
  }
});

test("set and removal resync the workflow only with committed declarations", async () => {
  let names = ["OLD"];
  const calls: string[][] = [];
  const deps: SecretServiceDeps = {
    authorize: async () => ({ folder: "app/prod", names, target: {}, repoId: "repo" }),
    runner: {
      provision: async context => { assert.deepEqual(context.names, names); calls.push(context.names); },
      publicKey: async () => ({ key_id: "one", public_key: "key" }),
      list: async () => [], put: async () => {}, remove: async () => {},
    },
    commit: async (_, next) => { names = next; },
  };
  const make = (method: string, extra: object) => new Request("https://web.test", {
    method, headers: { "content-type": "application/json" }, body: JSON.stringify({ folder: "app/prod", ...extra }),
  });
  assert.equal((await handleSecretsPut(make("PUT", { name: "NEW", key_id: "one", encrypted_value: "sealed" }), deps)).status, 200);
  assert.equal((await handleSecretsDelete(make("DELETE", { name: "OLD" }), deps)).status, 200);
  assert.deepEqual(calls, [["OLD"], ["OLD", "NEW"], ["NEW"]]);
});
