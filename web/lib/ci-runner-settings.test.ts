import test from "node:test";
import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { ciRunnerSettings, verifyCiInstallation, type CiInstallation } from "./ci-runner-settings.ts";
import { CiRunnerNotConfiguredError, parseCiRunnerConfig, resolveCiInstallation } from "./github-ci-config.ts";
import { ciBootstrapperWorkflow } from "./ci-runners.ts";

const env = { GITHUB_CI_MODE: "github", GITHUB_CI_APP_ID: "1", GITHUB_CI_APP_PRIVATE_KEY: "test" };
const target = { org: "acme", installationId: 7 };

test("BYO takes precedence, incomplete installations never mix, global fallback requires both fields", () => {
  for (const key of ["GITHUB_CI_APP_ID", "GITHUB_CI_APP_PRIVATE_KEY"]) {
    assert.throws(() => parseCiRunnerConfig({ ...env, [key]: "" }), /incomplete/);
  }
  const config = parseCiRunnerConfig(env);
  assert.throws(() => resolveCiInstallation(config), CiRunnerNotConfiguredError);
  assert.throws(() => resolveCiInstallation({ ...config, installationId: 1 }), /Workspace Settings/);
  const fallback = { ...config, org: "dedicated", installationId: 1 };
  assert.deepEqual(resolveCiInstallation(fallback), { org: "dedicated", installationId: 1 });
  assert.deepEqual(resolveCiInstallation(fallback, { org: "acme", installation_id: "7" }), target);
  assert.throws(() => resolveCiInstallation(fallback, { org: "acme", installation_id: null }), CiRunnerNotConfiguredError);
  const { audience } = parseCiRunnerConfig({ ...env, GITHUB_CI_OIDC_AUDIENCE: "client/ci", GITFACET_CI_OIDC_AUDIENCE: "old" });
  assert.match(ciBootstrapperWorkflow({ audience }), /audience=client%2Fci/);
});

test("workspace CI settings enforce active admin, same origin, strict inputs, verification and removal", async () => {
  let stored: CiInstallation | null = null;
  let verified = 0;
  let reads = 0;
  const appUrl = "https://web.test";
  function request(method: string, value?: unknown, role = "org:admin", origin = appUrl) {
    return ciRunnerSettings(new Request(appUrl, {
      method, headers: { "content-type": "application/json", origin }, body: JSON.stringify(value),
    }), {
      session: { userId: "user", orgId: "org", orgRole: role }, appUrl,
      mock: false,
      async ownedAccountId(orgId, login) { return orgId === "org" && login === "acme" ? 42 : null; },
      async verify(value, accountId) { verified++; return value.org === "acme" && accountId === 42; },
      async read(orgId) { reads++; assert.equal(orgId, "org"); return stored; },
      async save(orgId, value) { assert.equal(orgId, "org"); stored = value; return true; },
    });
  }
  for (const method of ["GET", "PUT", "DELETE"]) {
    assert.equal((await request(method, undefined, "org:member")).status, 403);
    assert.equal((await request(method, undefined, "org:admin", "https://other.test")).status, 403);
  }
  for (const invalid of [{ org: "a--b" }, { org: "-org" }, { other: true }, { installationId: "7" },
    { installationId: 0 }, { installationId: 1.1 }, { installationId: 2 ** 53 }]) {
    assert.equal((await request("PUT", { ...target, ...invalid })).status, 400);
  }
  assert.equal(verified + reads, 0);
  assert.equal((await request("PUT", { ...target, org: "wrong" })).status, 422);
  assert.equal(stored, null);
  assert.equal(verified, 0, "an unowned organization must never trigger an App lookup");
  assert.equal((await request("PUT", { ...target, org: "Acme" })).status, 200);
  assert.deepEqual((await request("GET")).body, { runner: target });
  assert.equal((await request("DELETE")).status, 200);
  assert.deepEqual((await request("GET")).body, { runner: null });
});

test("GitHub mode verifies installation ID, active organization and login using the CI App JWT", async () => {
  const key = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ format: "pem", type: "pkcs8" }).toString();
  const cfg = parseCiRunnerConfig({ ...env, GITHUB_CI_APP_PRIVATE_KEY: key });
  const app = { id: 7, account: { id: 42, login: "Acme", type: "Organization" }, suspended_at: null };
  for (const response of [app, null, { ...app, id: 8 }, { ...app, suspended_at: "today" },
    { ...app, account: { ...app.account, id: 43 } },
    { ...app, account: { ...app.account, login: "other" } }, { ...app, account: { ...app.account, type: "User" } }]) {
    const ok = await verifyCiInstallation(target, cfg, {
      apiUrl: "https://api.test", webUrl: "https://web.test",
      fetch: async (url, init) => {
        assert.equal(url, "https://api.test/app/installations/7");
        assert.match(new Headers(init?.headers).get("authorization")!, /^Bearer ey/);
        return response ? Response.json(response) : new Response(null, { status: 404 });
      },
    }, 42);
    assert.equal(ok, response === app);
  }
});
