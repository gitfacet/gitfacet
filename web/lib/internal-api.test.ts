// Internal route POST /api/internal/repo-token: secret (E1), body (E2), interface I4.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  checkInternalSecret,
  handleRepoTokenRequest,
  parseSigningRequired,
  resetInternalWarning,
} from "./internal-api.ts";
import { createTokenProvider } from "./github-app.ts";
import { generateKeyPairSync } from "node:crypto";
import type { RepoRow, RepoTokenDeps } from "./repo-token.ts";

const SECRET = "test-secret-0123456789abcdef0123456789";
const OLD = "old-secret-0123456789abcdef0123456789ab";
const ENV = { current: SECRET };
const ENV_UNSIGNED = { current: SECRET, signingRequired: false };
const ROW: RepoRow = { workspaceId: "ws-uuid", workspaceSlug: "acme", githubRepo: "acme/docs", githubRepoId: 42, installationId: 7, defaultBranch: "main" };

const deps: RepoTokenDeps = {
  listUserOrgIds: async (u) => (u === "user_alice" ? ["org_acme"] : []),
  findRepoForOrgs: async (repo, orgs) => (repo === "acme/docs" && orgs.includes("org_acme") ? ROW : null),
  findRepoForMachine: async () => null,
  getRepoToken: async () => ({ token: "ghs_TESTTOKEN", expiresAt: "2026-12-09T15:04:05Z" }),
};

function req(body: unknown, headers: Record<string, string> = {}): Request {
  return new Request("http://web.railway.internal:3000/api/internal/repo-token", {
    method: "POST",
    headers: { authorization: `Bearer ${SECRET}`, "content-type": "application/json", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

test("secret: missing, wrong, prefix, too short -> refused; current and previous accepted", () => {
  const quiet = () => {};
  assert.equal(checkInternalSecret(null, ENV, quiet), false);
  assert.equal(checkInternalSecret("Bearer nope", ENV, quiet), false);
  assert.equal(checkInternalSecret(`Bearer ${SECRET.slice(0, -1)}`, ENV, quiet), false);
  assert.equal(checkInternalSecret(`Bearer ${SECRET}x`, ENV, quiet), false);
  assert.equal(checkInternalSecret(`Bearer ${SECRET}`, ENV, quiet), true);
  assert.equal(checkInternalSecret(`Bearer ${OLD}`, { current: SECRET, previous: OLD }, quiet), true);
  assert.equal(checkInternalSecret(`Bearer short`, { current: SECRET, previous: "short" }, quiet), false);
});

test("secret shorter than 32 characters: route disabled, single error line", () => {
  test("omitted signingRequired fails closed for unsigned requests", async () => {
  const res = await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs" }), deps, ENV);
  assert.equal(res.status, 401);
  assert.deepEqual(await res.json(), { error: "unauthorized" });
});

resetInternalWarning();
  const lines: string[] = [];
  const short = "x".repeat(31);
  assert.equal(checkInternalSecret(`Bearer ${short}`, { current: short }, (m) => lines.push(m)), false);
  assert.equal(checkInternalSecret(`Bearer ${short}`, { current: short }, (m) => lines.push(m)), false);
  assert.equal(lines.length, 1);
  assert.ok(!lines[0].includes(short));
});

test("signing toggle accepts trimmed, case-insensitive false values", () => {
  for (const value of ["0", " false ", "OFF"]) assert.equal(parseSigningRequired(value), false);
  for (const value of [undefined, "1", " true ", "on", "unexpected"]) {
    assert.equal(parseSigningRequired(value), true);
  }
});

test("401 without secret or wrong secret, exact body", async () => {
  for (const auth of [undefined, "Bearer wrong", `Basic ${SECRET}`]) {
    const r = await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs" }, auth ? { authorization: auth } : { authorization: "" }), deps, ENV_UNSIGNED);
    assert.equal(r.status, 401);
    assert.deepEqual(await r.json(), { error: "unauthorized" });
    assert.equal(r.headers.get("cache-control"), "no-store");
  }
});

test("200: exact fields and Cache-Control: no-store", async () => {
  const r = await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs", refresh: false }), deps, ENV_UNSIGNED);
  assert.equal(r.status, 200);
  assert.equal(r.headers.get("cache-control"), "no-store");
  assert.deepEqual(await r.json(), {
    workspace_id: "ws-uuid",
    workspace_slug: "acme",
    repo: "acme/docs",
    branch: "main",
    token: "ghs_TESTTOKEN",
    expires_at: "2026-12-09T15:04:05Z",
  });
});

test("400: non-JSON Content-Type, body > 4 KiB, invalid JSON, malformed inputs", async () => {
  const bad = [
    req({ user_id: "user_alice", repo: "acme/docs" }, { "content-type": "text/plain" }),
    req({ user_id: "user_alice", repo: "acme/docs", pad: "x".repeat(5000) }),
    req("{not json"),
    req([1, 2]),
    req({ user_id: "alice", repo: "acme/docs" }),
    req({ user_id: "user_alice", repo: "acme/.." }),
  ];
  for (const r of bad) {
    const res = await handleRepoTokenRequest(r, deps, ENV_UNSIGNED);
    assert.equal(res.status, 400);
    assert.equal(((await res.json()) as { error: string }).error, "invalid_request");
  }
  const ok = await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs" }, { "content-type": "application/json; charset=utf-8" }), deps, ENV_UNSIGNED);
  assert.equal(ok.status, 200);
});

test("identical 403 for all denials; 503 if a dependency fails", async () => {
  const bodies = new Set<string>();
  for (const [user, repo] of [
    ["user_alice", "acme/other"],
    ["user_mallory", "acme/docs"],
  ]) {
    const r = await handleRepoTokenRequest(req({ user_id: user, repo }), deps, ENV_UNSIGNED);
    assert.equal(r.status, 403);
    bodies.add(await r.text());
  }
  assert.deepEqual([...bodies], ['{"error":"forbidden"}']);
  const down = await handleRepoTokenRequest(
    req({ user_id: "user_alice", repo: "acme/docs" }),
    { ...deps, listUserOrgIds: async () => Promise.reject(new Error("auth store down")) },
    ENV_UNSIGNED,
  );
  assert.equal(down.status, 503);
  assert.deepEqual(await down.json(), { error: "unavailable" });
});

test("refresh: true bypasses installation token cache", async () => {
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  let n = 0;
  const provider = createTokenProvider({
    appId: "1",
    privateKey: () => privateKey,
    client: {
      createInstallationToken: async () => ({ token: `ghs_T${++n}`, expires_at: new Date(Date.now() + 3600_000).toISOString() }),
      getInstallation: async () => null,
      listInstallationRepos: async () => [],
    },
  });
  const d: RepoTokenDeps = { ...deps, getRepoToken: (row, o) => provider.repoToken(row, o) };
  const t1 = await (await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs" }), d, ENV_UNSIGNED)).json();
  const t2 = await (await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs" }), d, ENV_UNSIGNED)).json();
  const t3 = await (await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs", refresh: true }), d, ENV_UNSIGNED)).json();
  assert.equal(t1.token, "ghs_T1");
  assert.equal(t2.token, "ghs_T1");
  assert.equal(t3.token, "ghs_T2");
  assert.equal(n, 2);
});

test("omitted signingRequired fails closed for unsigned requests", async () => {
  const res = await handleRepoTokenRequest(req({ user_id: "user_alice", repo: "acme/docs" }), deps, ENV);
  assert.equal(res.status, 401);
  assert.deepEqual(await res.json(), { error: "unauthorized" });
});

resetInternalWarning();
test("HMAC request signatures accept the canonical request once and reject replay, expiry, and tampering", async () => {
  const { createHash, createHmac } = await import("node:crypto");
  const signedEnv = { current: SECRET, signingRequired: true };
  const body = JSON.stringify({ user_id: "user_alice", repo: "acme/docs" });
  const sign = (method: string, url: string, timestamp: number, nonce: string, raw = body) => {
    const canonical = `${method}\n${new URL(url).pathname}${new URL(url).search}\n${timestamp}\n${nonce}\n${createHash("sha256").update(raw).digest("hex")}`;
    return `sha256=${createHmac("sha256", SECRET).update(canonical).digest("hex")}`;
  };
  const now = Math.floor(Date.now() / 1000);
  const make = (
    url: string,
    method: string,
    timestamp = now,
    raw = body,
    nonce = "0123456789abcdef0123456789abcdef",
    signature = sign("POST", "http://web.railway.internal:3000/api/internal/repo-token", timestamp, nonce, raw),
  ) =>
    new Request(url, {
      method,
      headers: {
        authorization: `Bearer ${SECRET}`,
        "content-type": "application/json",
        "x-gitfacet-timestamp": String(timestamp),
        "x-gitfacet-nonce": nonce,
        "x-gitfacet-signature": signature,
      },
      body: raw,
    });
  const first = await handleRepoTokenRequest(make("http://web.railway.internal:3000/api/internal/repo-token", "POST"), deps, signedEnv);
  assert.equal(first.status, 200);
  const replay = await handleRepoTokenRequest(make("http://web.railway.internal:3000/api/internal/repo-token", "POST"), deps, signedEnv);
  assert.equal(replay.status, 401);
  const retry = await handleRepoTokenRequest(
    make(
      "http://web.railway.internal:3000/api/internal/repo-token",
      "POST",
      now,
      body,
      "fedcba9876543210fedcba9876543210",
    ),
    deps,
    signedEnv,
  );
  assert.equal(retry.status, 200);
  const expired = await handleRepoTokenRequest(make("http://web.railway.internal:3000/api/internal/repo-token", "POST", now - 61), deps, signedEnv);
  assert.equal(expired.status, 401);
  const wrongMethod = await handleRepoTokenRequest(make("http://web.railway.internal:3000/api/internal/repo-token", "PUT"), deps, signedEnv);
  assert.equal(wrongMethod.status, 401);
  const wrongPath = await handleRepoTokenRequest(make("http://web.railway.internal:3000/api/internal/repo-token?x=1", "POST"), deps, signedEnv);
  assert.equal(wrongPath.status, 401);
  const tampered = await handleRepoTokenRequest(
    make(
      "http://web.railway.internal:3000/api/internal/repo-token",
      "POST",
      now,
      JSON.stringify({ user_id: "user_alice", repo: "acme/other" }),
      "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      sign(
        "POST",
        "http://web.railway.internal:3000/api/internal/repo-token",
        now,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        body,
      ),
    ),
    deps,
    signedEnv,
  );
  assert.equal(tampered.status, 401);
});
