import test from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { declaredSecrets, humanFolderAdmin, validSecretName } from "./ci-secret-policy.ts";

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
