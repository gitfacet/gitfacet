import { FLY_ORG, flyAudience } from "./fly-ci-config.ts";
import { createPublicKey, verify as verifySignature } from "node:crypto";
export type CiOidcJwk = JsonWebKey & { kid?: string; alg?: string; use?: string };
export type CiOidcClaims = { iss: string; aud: string; exp: number; nbf?: number; repository: string; workflow_ref: string; run_id: string | number; [key: string]: unknown };
export type CiOidcExpected = { runner_org: string; runner_repo: string; audience?: string; now?: number };
export type CiOidcOptions = { fetch?: typeof fetch; jwks?: () => Promise<{ keys: CiOidcJwk[] }>; now?: () => number; cacheTtlMs?: number };
const ISSUER = "https://token.actions.githubusercontent.com";
const JWKS = `${ISSUER}/.well-known/jwks`;
const cache = new Map<string, { expiresAt: number; keys: CiOidcJwk[] }>();
function part(raw: string): unknown { return JSON.parse(Buffer.from(raw, "base64url").toString("utf8")); }
function object(v: unknown): v is Record<string, unknown> { return !!v && typeof v === "object" && !Array.isArray(v); }
async function fetchKeys(url: string, opts: CiOidcOptions, refresh = false): Promise<CiOidcJwk[]> {
  const now = opts.now?.() ?? Date.now();
  const cached = cache.get(url);
  if (!refresh && cached && cached.expiresAt > now) return cached.keys;
  let body: { keys: CiOidcJwk[] };
  if (opts.jwks) body = await opts.jwks();
  else {
    const response = await (opts.fetch ?? fetch)(url, { signal: AbortSignal.timeout(5_000), redirect: "error", cache: "no-store" });
    if (!response.ok) throw new Error("OIDC JWKS unavailable");
    body = await response.json();
  }
  if (!body || !Array.isArray(body.keys) || !body.keys.length) throw new Error("invalid OIDC JWKS");
  cache.set(url, { keys: body.keys, expiresAt: now + (opts.cacheTtlMs ?? 300_000) });
  return body.keys;
}
export function resetCiOidcCacheForTests() { cache.clear(); }
async function signedClaims(token: string, url: string, opts: CiOidcOptions) {
  const pieces = token.split("."); if (pieces.length !== 3 || pieces.some((p) => !p)) throw new Error("invalid OIDC token");
  const header = part(pieces[0]); const claims = part(pieces[1]);
  if (!object(header) || !object(claims) || typeof header.kid !== "string" || !header.kid || (header.alg !== "RS256" && header.alg !== "ES256")) throw new Error("invalid OIDC token");
  let keys = await fetchKeys(url, opts); let key = keys.find((k) => k.kid === header.kid);
  if (!key) { keys = await fetchKeys(url, opts, true); key = keys.find((k) => k.kid === header.kid); }
  if (!key || (key.use && key.use !== "sig") ||
    (header.alg === "RS256" ? key.kty !== "RSA" : key.kty !== "EC" || key.crv !== "P-256") ||
    (key.alg && key.alg !== header.alg)) throw new Error("unknown OIDC signing key");
  const publicKey = createPublicKey({ key, format: "jwk" });
  const valid = verifySignature("sha256", Buffer.from(`${pieces[0]}.${pieces[1]}`), header.alg === "ES256" ? { key: publicKey, dsaEncoding: "ieee-p1363" } : publicKey, Buffer.from(pieces[2], "base64url"));
  if (!valid) throw new Error("invalid OIDC signature");
  return claims;
}
export async function verifyCiOidcToken(token: string, expected: CiOidcExpected, opts: CiOidcOptions = {}): Promise<CiOidcClaims & { run_id: number }> {
  const claims = await signedClaims(token, JWKS, opts);
  const now = expected.now ?? Math.floor((opts.now?.() ?? Date.now()) / 1000);
  const audience = expected.audience?.trim() || process.env.GITHUB_CI_OIDC_AUDIENCE?.trim() || process.env.GITFACET_CI_OIDC_AUDIENCE?.trim() || "gitfacet-ci";
  if (claims.iss !== ISSUER || claims.aud !== audience || typeof claims.exp !== "number" || claims.exp <= now || (claims.nbf !== undefined && (typeof claims.nbf !== "number" || claims.nbf > now))) throw new Error("invalid OIDC claims");
  const repo = `${expected.runner_org}/${expected.runner_repo}`;
  if (typeof claims.repository !== "string" || claims.repository.toLowerCase() !== repo.toLowerCase() || claims.workflow_ref !== `${claims.repository}/.github/workflows/gitfacet-run.yml@refs/heads/main`) throw new Error("invalid OIDC repository or workflow");
  const runId = typeof claims.run_id === "number" ? claims.run_id : typeof claims.run_id === "string" && /^[1-9]\d*$/.test(claims.run_id) ? Number(claims.run_id) : NaN;
  if (!Number.isSafeInteger(runId) || runId <= 0) throw new Error("invalid OIDC run id");
  return { ...(claims as CiOidcClaims), run_id: runId };
}

type FlyExpected = { org: string; app_name: string; machine_id: string; audience?: string; now?: number };
export async function verifyFlyCiOidcToken(token: string, expected: FlyExpected, opts: CiOidcOptions = {}) {
  if (!FLY_ORG.test(expected.org) || !expected.app_name || !expected.machine_id?.trim()) throw new Error("Invalid Fly identity");
  const issuer = "https://oidc.fly.io/" + expected.org;
  const claims = await signedClaims(token, issuer + "/.well-known/jwks.json", opts);
  const now = expected.now ?? Math.floor((opts.now?.() ?? Date.now()) / 1000);
  if (claims.iss !== issuer || claims.aud !== (expected.audience?.trim() || flyAudience(process.env)) ||
      typeof claims.exp !== "number" || !Number.isFinite(claims.exp) || claims.exp <= now ||
      (claims.nbf !== undefined && (typeof claims.nbf !== "number" || claims.nbf > now)) ||
      claims.app_name !== expected.app_name || claims.machine_id !== expected.machine_id) {
    throw new Error("Invalid Fly OIDC claims");
  }
  return claims;
}
