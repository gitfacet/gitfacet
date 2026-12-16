// App token (RS256 JWT) and installation tokens (§4.4), offline.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createVerify, generateKeyPairSync } from "node:crypto";
import {
  APP_PERMISSIONS,
  createAppJwt,
  createGitHubClient,
  createTokenProvider,
  GitHubHttpError,
  InstallationTokenError,
  parsePrivateKey,
  TOKEN_MIN_REMAINING_MS,
} from "./github-app.ts";
import { fakeFetch } from "./testing/memory-store.ts";

const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const PEM = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
const RSA_PEM = privateKey.export({ type: "pkcs1", format: "pem" }).toString();

function decode(jwt: string) {
  const [h, p, s] = jwt.split(".");
  const verify = createVerify("RSA-SHA256");
  verify.update(`${h}.${p}`);
  return {
    header: JSON.parse(Buffer.from(h, "base64url").toString()),
    payload: JSON.parse(Buffer.from(p, "base64url").toString()),
    valid: verify.verify(publicKey, Buffer.from(s, "base64url")),
  };
}

test("app token: RS256, verifiable, iss = GITHUB_APP_ID, at most 10 minutes", () => {
  const now = 1_800_000_000;
  const { jwt } = createAppJwt("123456", privateKey, now);
  const d = decode(jwt);
  assert.equal(d.valid, true);
  assert.deepEqual(d.header, { alg: "RS256", typ: "JWT" });
  assert.equal(d.payload.iss, "123456");
  assert.equal(d.payload.iat, now - 60);
  assert.ok(d.payload.exp - d.payload.iat <= 600);
  assert.ok(d.payload.exp > now);
});

test("key accepted as PEM, single-line PEM with \\n, and base64", () => {
  const forms = [PEM, RSA_PEM, PEM.replace(/\n/g, "\\n"), RSA_PEM.trim().replace(/\n/g, "\\n"), Buffer.from(PEM).toString("base64")];
  for (const raw of forms) {
    const key = parsePrivateKey(raw);
    assert.equal(decode(createAppJwt("1", key, 1_800_000_000).jwt).valid, true);
  }
  assert.throws(() => parsePrivateKey("not a key"));
});

function provider(opts: { status?: number; expiresInMs?: number; delayMs?: number } = {}) {
  let clock = Date.parse("2026-12-09T12:00:00Z");
  const bodies: unknown[] = [];
  let n = 0;
  const p = createTokenProvider({
    appId: "1",
    privateKey: () => privateKey,
    now: () => clock,
    log: () => {},
    client: {
      async createInstallationToken(_jwt, _id, body) {
        bodies.push(body);
        n++;
        if (opts.delayMs) await new Promise((r) => setTimeout(r, opts.delayMs));
        if (opts.status !== undefined) throw new GitHubHttpError(opts.status, "token");
        return { token: `ghs_T${n}`, expires_at: new Date(clock + (opts.expiresInMs ?? 3600_000)).toISOString() };
      },
      getInstallation: async () => null,
      listInstallationRepos: async () => [],
    },
  });
  return { p, bodies, calls: () => n, tick: (ms: number) => (clock += ms) };
}

const TARGET = { installationId: 7, githubRepoId: 42, githubRepo: "acme/company-brain" };

test("request body scoped to exactly one repository", async () => {
  const t = provider();
  await t.p.repoToken(TARGET);
  assert.equal(JSON.stringify(t.bodies[0]), '{"repositories":["company-brain"],"permissions":{"contents":"write","metadata":"read"}}');
});

test("two close requests -> single call", async () => {
  const t = provider();
  const a = await t.p.repoToken(TARGET);
  t.tick(60_000);
  const b = await t.p.repoToken(TARGET);
  assert.equal(t.calls(), 1);
  assert.equal(a.token, b.token);
});

test("two concurrent requests -> single call", async () => {
  const t = provider({ delayMs: 20 });
  const [a, b] = await Promise.all([t.p.repoToken(TARGET), t.p.repoToken(TARGET)]);
  assert.equal(t.calls(), 1);
  assert.equal(a.token, b.token);
});

test("entry ignored with under 10 minutes left; never cached beyond 50 minutes", async () => {
  const t = provider({ expiresInMs: 3600_000 });
  await t.p.repoToken(TARGET);
  t.tick(3600_000 - TOKEN_MIN_REMAINING_MS + 1000); // < 10 min remaining
  await t.p.repoToken(TARGET);
  assert.equal(t.calls(), 2);

  const u = provider({ expiresInMs: 8 * 3600_000 });
  await u.p.repoToken(TARGET);
  u.tick(50 * 60_000);
  await u.p.repoToken(TARGET);
  assert.equal(u.calls(), 2);
});

test("refresh ignores and replaces entry; evict by installation", async () => {
  const t = provider();
  await t.p.repoToken(TARGET);
  const r = await t.p.repoToken(TARGET, { refresh: true });
  assert.equal(r.token, "ghs_T2");
  assert.equal((await t.p.repoToken(TARGET)).token, "ghs_T2");
  t.p.forgetInstallation(7);
  assert.equal((await t.p.repoToken(TARGET)).token, "ghs_T3");
});

test("error table from §4.4", async () => {
  const cases: [number, string, string][] = [
    [404, "gone", "ForbiddenError"],
    [422, "gone", "ForbiddenError"],
    [403, "suspended", "ForbiddenError"],
    [401, "app_rejected", "UnavailableError"],
    [500, "unavailable", "UnavailableError"],
    [502, "unavailable", "UnavailableError"],
    [0, "unavailable", "UnavailableError"], // timeout / network
  ];
  for (const [status, failure, name] of cases) {
    const t = provider({ status });
    await assert.rejects(t.p.repoToken(TARGET), (err: unknown) => {
      assert.ok(err instanceof InstallationTokenError);
      assert.equal(err.failure, failure, String(status));
      assert.equal(err.name, name);
      assert.ok(!String(err.message).includes("ghs_"));
      return true;
    });
    assert.equal(t.p.cacheSize(), 0);
  }
});

test("sync token: metadata only, never cached", async () => {
  const t = provider();
  await t.p.metadataToken(7);
  await t.p.metadataToken(7);
  assert.equal(t.calls(), 2);
  assert.equal(t.p.cacheSize(), 0);
  assert.deepEqual(t.bodies[0], { permissions: { metadata: "read" } });
});

test("REST client: Link pagination, headers, timeout", async () => {
  const f = fakeFetch({
    "GET /installation/repositories?per_page=100": () => ({
      status: 200,
      body: { repositories: [{ id: 1, full_name: "a/x" }] },
      headers: { link: '<https://api.test/installation/repositories?per_page=100&page=2>; rel="next"' },
    }),
    "GET /installation/repositories?per_page=100&page=2": () => ({ status: 200, body: { repositories: [{ id: 2, full_name: "a/y" }] } }),
  });
  const c = createGitHubClient({ apiUrl: "https://api.test", webUrl: "https://web.test", fetch: f });
  const repos = await c.listInstallationRepos("ghs_X");
  assert.deepEqual(repos.map((r) => r.id), [1, 2]);
  assert.equal(f.log[0].headers.authorization, "token ghs_X");
  assert.equal(f.log[0].headers["x-github-api-version"], "2022-11-28");
});

test("org membership: admin, not a member (404), App missing Members: read (403), other 403", async () => {
  const f = fakeFetch({
    "GET /user/memberships/orgs/acme": () => ({ status: 200, body: { state: "active", role: "admin" } }),
    "GET /user/memberships/orgs/locked": () => ({
      status: 403,
      body: { message: "Resource not accessible by integration", documentation_url: "https://docs.github.com/rest/orgs/members" },
    }),
    "GET /user/memberships/orgs/sso": () => ({ status: 403, body: { message: "Resource protected by organization SAML enforcement." } }),
  });
  const logs: string[] = [];
  const c = createGitHubClient({ apiUrl: "https://api.test", webUrl: "https://web.test", fetch: f, log: (m) => void logs.push(m) });

  assert.deepEqual(await c.getOrgMembership("ghu_X", "acme"), { state: "active", role: "admin" });
  assert.equal(f.log[0].headers.authorization, "Bearer ghu_X");
  assert.equal(await c.getOrgMembership("ghu_X", "nobody"), null);
  assert.deepEqual(logs, [], "a plain non-member is not logged");

  assert.equal(await c.getOrgMembership("ghu_X", "locked"), APP_PERMISSIONS);
  assert.equal(logs.length, 1);
  assert.match(logs[0], /locked/);
  assert.match(logs[0], /Members: read/);
  assert.ok(!logs[0].includes("ghu_X"), "the token is never logged");

  assert.equal(await c.getOrgMembership("ghu_X", "sso"), null);
  assert.equal(logs.length, 2);
  assert.match(logs[1], /SAML/);
});
