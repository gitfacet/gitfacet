// Jeton d'application (JWT RS256) et jetons d'installation (§4.4), sans réseau.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createVerify, generateKeyPairSync } from "node:crypto";
import {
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

test("jeton d'application : RS256, vérifiable, iss = GITHUB_APP_ID, 10 minutes au plus", () => {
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

test("clé acceptée en PEM, en PEM à \\n littéraux et en base64", () => {
  const forms = [PEM, RSA_PEM, PEM.replace(/\n/g, "\\n"), RSA_PEM.trim().replace(/\n/g, "\\n"), Buffer.from(PEM).toString("base64")];
  for (const raw of forms) {
    const key = parsePrivateKey(raw);
    assert.equal(decode(createAppJwt("1", key, 1_800_000_000).jwt).valid, true);
  }
  assert.throws(() => parsePrivateKey("pas une clé"));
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
        if (opts.status !== undefined) throw new GitHubHttpError(opts.status, "jeton");
        return { token: `ghs_T${n}`, expires_at: new Date(clock + (opts.expiresInMs ?? 3600_000)).toISOString() };
      },
      getInstallation: async () => null,
      listInstallationRepos: async () => [],
    },
  });
  return { p, bodies, calls: () => n, tick: (ms: number) => (clock += ms) };
}

const TARGET = { installationId: 7, githubRepoId: 42, githubRepo: "acme/company-brain" };

test("corps de la demande exactement limité à un dépôt", async () => {
  const t = provider();
  await t.p.repoToken(TARGET);
  assert.equal(JSON.stringify(t.bodies[0]), '{"repositories":["company-brain"],"permissions":{"contents":"write","metadata":"read"}}');
});

test("deux demandes rapprochées → un seul appel", async () => {
  const t = provider();
  const a = await t.p.repoToken(TARGET);
  t.tick(60_000);
  const b = await t.p.repoToken(TARGET);
  assert.equal(t.calls(), 1);
  assert.equal(a.token, b.token);
});

test("deux demandes simultanées → un seul appel", async () => {
  const t = provider({ delayMs: 20 });
  const [a, b] = await Promise.all([t.p.repoToken(TARGET), t.p.repoToken(TARGET)]);
  assert.equal(t.calls(), 1);
  assert.equal(a.token, b.token);
});

test("entrée ignorée à moins de 10 minutes de l'échéance ; jamais plus de 50 minutes", async () => {
  const t = provider({ expiresInMs: 3600_000 });
  await t.p.repoToken(TARGET);
  t.tick(3600_000 - TOKEN_MIN_REMAINING_MS + 1000); // il reste < 10 min
  await t.p.repoToken(TARGET);
  assert.equal(t.calls(), 2);

  const u = provider({ expiresInMs: 8 * 3600_000 });
  await u.p.repoToken(TARGET);
  u.tick(50 * 60_000);
  await u.p.repoToken(TARGET);
  assert.equal(u.calls(), 2);
});

test("refresh ignore et remplace l'entrée ; oubli par installation", async () => {
  const t = provider();
  await t.p.repoToken(TARGET);
  const r = await t.p.repoToken(TARGET, { refresh: true });
  assert.equal(r.token, "ghs_T2");
  assert.equal((await t.p.repoToken(TARGET)).token, "ghs_T2");
  t.p.forgetInstallation(7);
  assert.equal((await t.p.repoToken(TARGET)).token, "ghs_T3");
});

test("table des erreurs du §4.4", async () => {
  const cases: [number, string, string][] = [
    [404, "gone", "ForbiddenError"],
    [422, "gone", "ForbiddenError"],
    [403, "suspended", "ForbiddenError"],
    [401, "app_rejected", "UnavailableError"],
    [500, "unavailable", "UnavailableError"],
    [502, "unavailable", "UnavailableError"],
    [0, "unavailable", "UnavailableError"], // délai dépassé / réseau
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

test("jeton de synchronisation : metadata seulement, jamais en cache", async () => {
  const t = provider();
  await t.p.metadataToken(7);
  await t.p.metadataToken(7);
  assert.equal(t.calls(), 2);
  assert.equal(t.p.cacheSize(), 0);
  assert.deepEqual(t.bodies[0], { permissions: { metadata: "read" } });
});

test("client REST : pagination par Link, en-têtes, délai", async () => {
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
