import { createPublicKey, verify as verifySignature } from "node:crypto";
export type CiOidcJwk = JsonWebKey & { kid?: string; alg?: string; use?: string };
export type CiOidcClaims = { iss: string; aud: string; exp: number; nbf?: number; repository: string; workflow_ref: string; run_id: string | number; [key: string]: unknown };
export type CiOidcExpected = { runner_org: string; runner_repo: string; audience?: string; now?: number };
export type CiOidcOptions = { fetch?: typeof fetch; jwks?: () => Promise<{ keys: CiOidcJwk[] }>; now?: () => number; cacheTtlMs?: number };
const ISSUER = "https://token.actions.githubusercontent.com";
const JWKS = `${ISSUER}/.well-known/jwks`;
let cached: { expiresAt: number; keys: CiOidcJwk[] } | null = null;
function part(raw: string): unknown { return JSON.parse(Buffer.from(raw, "base64url").toString("utf8")); }
function object(v: unknown): v is Record<string, unknown> { return !!v && typeof v === "object" && !Array.isArray(v); }
async function fetchKeys(opts: CiOidcOptions, refresh = false): Promise<CiOidcJwk[]> {
  const now = opts.now?.() ?? Date.now();
  if (!refresh && cached && cached.expiresAt > now) return cached.keys;
  const body = opts.jwks ? await opts.jwks() : await (async () => { const controller = new AbortController(); const timer = setTimeout(() => controller.abort(), 5_000); try { const r = await (opts.fetch ?? fetch)(JWKS, { signal: controller.signal }); if (!r.ok) throw new Error("GitHub Actions JWKS unavailable"); return (await r.json()) as { keys: CiOidcJwk[] }; } finally { clearTimeout(timer); } })();
  if (!body || !Array.isArray(body.keys) || !body.keys.length) throw new Error("invalid GitHub Actions JWKS");
  cached = { keys: body.keys, expiresAt: now + (opts.cacheTtlMs ?? 300_000) };
  return cached.keys;
}
export function resetCiOidcCacheForTests() { cached = null; }
export async function verifyCiOidcToken(token: string, expected: CiOidcExpected, opts: CiOidcOptions = {}): Promise<CiOidcClaims & { run_id: number }> {
  const pieces = token.split("."); if (pieces.length !== 3 || pieces.some((p) => !p)) throw new Error("invalid OIDC token");
  const header = part(pieces[0]); const claims = part(pieces[1]);
  if (!object(header) || !object(claims) || typeof header.kid !== "string" || !header.kid || (header.alg !== "RS256" && header.alg !== "ES256")) throw new Error("invalid OIDC token");
  let keys = await fetchKeys(opts); let key = keys.find((k) => k.kid === header.kid);
  if (!key) { keys = await fetchKeys(opts, true); key = keys.find((k) => k.kid === header.kid); }
  if (!key || (key.alg && key.alg !== header.alg)) throw new Error("unknown OIDC signing key");
  const publicKey = createPublicKey({ key, format: "jwk" });
  const valid = verifySignature("sha256", Buffer.from(`${pieces[0]}.${pieces[1]}`), header.alg === "ES256" ? { key: publicKey, dsaEncoding: "ieee-p1363" } : publicKey, Buffer.from(pieces[2], "base64url"));
  if (!valid) throw new Error("invalid OIDC signature");
  const now = expected.now ?? Math.floor((opts.now?.() ?? Date.now()) / 1000);
  const audience = expected.audience?.trim() || process.env.GITHUB_CI_OIDC_AUDIENCE?.trim() || process.env.GITFACET_CI_OIDC_AUDIENCE?.trim() || "gitfacet-ci";
  if (claims.iss !== ISSUER || claims.aud !== audience || typeof claims.exp !== "number" || claims.exp <= now || (claims.nbf !== undefined && (typeof claims.nbf !== "number" || claims.nbf > now))) throw new Error("invalid OIDC claims");
  const repo = `${expected.runner_org}/${expected.runner_repo}`;
  if (typeof claims.repository !== "string" || claims.repository.toLowerCase() !== repo.toLowerCase() || claims.workflow_ref !== `${claims.repository}/.github/workflows/gitfacet-run.yml@refs/heads/main`) throw new Error("invalid OIDC repository or workflow");
  const runId = typeof claims.run_id === "number" ? claims.run_id : typeof claims.run_id === "string" && /^[1-9]\d*$/.test(claims.run_id) ? Number(claims.run_id) : NaN;
  if (!Number.isSafeInteger(runId) || runId <= 0) throw new Error("invalid OIDC run id");
  return { ...(claims as CiOidcClaims), run_id: runId };
}
