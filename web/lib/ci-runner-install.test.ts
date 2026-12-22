import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { createGitHubClient } from "./github-app.ts";
import { CI_INSTALL_COOKIE, clearCiInstall, finishCiInstall, startCiInstall } from "./ci-runner-install.ts";
import { ciRunnerSettings, type CiInstallation } from "./ci-runner-settings.ts";
import { ciRunnerBindings } from "./server/ci-runner-bindings.ts";
import type { Queryable } from "./server/db.ts";

const session = { orgId: "tenant", userId: "admin", orgRole: "org:admin" };
const target = { org: "acme-ci", installationId: 7 };

test("CI OAuth binds the session and cookie, proves installation access and admin rights, then revokes the token", async () => {
  const calls: string[] = [];
  const saved: CiInstallation[] = [];
  let active = true;
  let owner = true;
  let validApp = true;
  let now = 100;
  const github = createGitHubClient({
    webUrl: "https://github.test", apiUrl: "https://api.test", clientId: "ci", clientSecret: "fixture",
    async fetch(url, init) {
      const path = new URL(url).pathname;
      calls.push(path);
      if (path === "/login/oauth/access_token") {
        assert.equal(JSON.parse(String(init?.body)).code, "oauth-code");
        return Response.json({ access_token: "fixture-token" });
      }
      if (path === "/applications/ci/token") {
        assert.equal(init?.method, "DELETE");
        return new Response(null, { status: 204 });
      }
      assert.equal(new Headers(init?.headers).get("authorization"), "Bearer fixture-token");
      if (path === "/user/installations") return Response.json({ installations: [{
        id: 7, suspended_at: active ? null : "today", account: { id: 42, login: "Acme-CI", type: "Organization" },
      }] });
      if (path === "/user/memberships/orgs/Acme-CI") return Response.json({ state: "active", role: owner ? "admin" : "member" });
      assert.fail("unexpected GitHub request");
    },
  });
  const deps = {
    github, webUrl: "https://github.test", appSlug: "ci", stateSecret: "s".repeat(32), nowSec: () => now,
    async verify(value: CiInstallation, accountId: number) {
      assert.deepEqual(value, target);
      assert.equal(accountId, 42);
      calls.push("verify");
      return validApp;
    },
    async save(orgId: string, value: CiInstallation) {
      assert.equal(orgId, session.orgId);
      saved.push(value);
      calls.push("save");
      return true;
    },
  };
  assert.equal(startCiInstall({ ...session, orgRole: "org:member" }, deps), null);
  const start = startCiInstall(session, deps)!;
  const url = new URL(start.redirect);
  assert.equal(url.pathname, "/apps/ci/installations/new");
  const nonce = start.cookies[0].value;
  assert.equal(start.cookies[0].name, CI_INSTALL_COOKIE);
  assert.deepEqual(clearCiInstall(), { ...start.cookies[0], value: "", maxAge: 0 });
  const params = { state: url.searchParams.get("state")!, installation_id: "7", setup_action: "install", code: "oauth-code" };
  for (const change of [{ state: params.state + "x" }, { code: null }, { installation_id: null }, { setup_action: "request" }]) {
    assert.equal(await finishCiInstall({ ...params, ...change }, session, nonce, deps), false);
  }
  for (const change of [{ userId: "other" }, { orgId: "other" }, { orgRole: "org:member" }]) {
    assert.equal(await finishCiInstall(params, { ...session, ...change }, nonce, deps), false);
  }
  assert.equal(await finishCiInstall(params, session, "wrong", deps), false);
  now += 600;
  assert.equal(await finishCiInstall(params, session, nonce, deps), false);
  assert.deepEqual(calls, []);
  now = 100;
  assert.equal(await finishCiInstall({ ...params, installation_id: "8" }, session, nonce, deps), false);
  assert.deepEqual(calls.splice(0), ["/login/oauth/access_token", "/user/installations", "/applications/ci/token"]);
  active = false;
  assert.equal(await finishCiInstall(params, session, nonce, deps), false);
  active = true;
  owner = false;
  assert.equal(await finishCiInstall(params, session, nonce, deps), false);
  assert.ok(!calls.includes("verify"));
  owner = true;
  validApp = false;
  assert.equal(await finishCiInstall(params, session, nonce, deps), false);
  assert.deepEqual(saved, []);
  assert.equal(calls.filter(path => path === "/applications/ci/token").length, 3);
  calls.length = 0;
  validApp = true;
  assert.equal(await finishCiInstall(params, session, nonce, deps), true);
  assert.deepEqual(saved, [target]);
  assert.deepEqual(calls, ["/login/oauth/access_token", "/user/installations", "/user/memberships/orgs/Acme-CI",
    "verify", "save", "/applications/ci/token"]);
});

test("one workspace per CI installation, with local proof before lookup and revalidation on write", async (t) => {
  const pg = new PGlite();
  t.after(() => pg.close());
  await pg.exec(`CREATE TABLE workspaces(id uuid PRIMARY KEY DEFAULT gen_random_uuid(), org_id text UNIQUE);
    CREATE TABLE github_installations(workspace_id uuid, account_type text, status text, account_login text, account_id bigint);
    INSERT INTO workspaces(org_id) VALUES ('tenant'),('other');
    INSERT INTO github_installations SELECT id,'Organization','active','Acme-CI',42 FROM workspaces WHERE org_id='other';`);
  for (const name of ["0012_ci_runner_settings", "0014_ci_runner_installation_owner", "0014_ci_runner_installation_owner"]) {
    await pg.exec(readFileSync(new URL(`../db/migrations/${name}.sql`, import.meta.url), "utf8"));
  }
  const bindings = ciRunnerBindings({
    async query(sql: string, values: unknown[] = []) {
      const result = await pg.query(sql, values);
      return { rows: result.rows, rowCount: result.affectedRows };
    },
  } as Queryable);
  let lookups = 0;
  const appUrl = "https://web.test";
  const put = () => ciRunnerSettings(new Request(appUrl, {
    method: "PUT", headers: { origin: appUrl, "content-type": "application/json" }, body: JSON.stringify(target),
  }), {
    ...bindings, session, appUrl, mock: false, read: async () => null,
    verify: async (_, id) => { lookups++; return id === 42; },
  });
  const refused = { status: 422, body: { error: "invalid_installation" } };
  assert.deepEqual(await put(), refused);
  await pg.exec("UPDATE github_installations SET workspace_id=(SELECT id FROM workspaces WHERE org_id='tenant'), status='suspended'");
  assert.deepEqual(await put(), refused);
  await pg.exec("UPDATE github_installations SET status='active', account_type='User'");
  assert.deepEqual(await put(), refused);
  assert.equal(lookups, 0);
  await pg.exec("UPDATE github_installations SET account_type='Organization'");
  // An OAuth-approved connection can already own this CI installation.
  assert.equal(await bindings.save("other", target, null), true);
  assert.deepEqual(await put(), refused);
  assert.equal(lookups, 1);
  assert.equal(await bindings.save("other", null, null), true);
  assert.equal((await put()).status, 200);
  assert.equal(await bindings.save("other", target, null), false);
  assert.equal((await put()).status, 200);
  await pg.exec("UPDATE github_installations SET status='deleted'");
  assert.equal(await bindings.save("tenant", { ...target, installationId: 8 }, 42), false);
  assert.deepEqual((await pg.query("SELECT org_id FROM workspaces WHERE ci_runner_installation_id=7")).rows, [{ org_id: "tenant" }]);
});
