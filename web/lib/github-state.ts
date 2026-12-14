// Signed installation `state` (§4.3.3) and chooser cookie `gf_claim` (§4.3.5).
// Format: v1.<base64url payload>.<base64url HMAC-SHA256 of "v1.<payload>">.
import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";

export const STATE_TTL_SEC = 600;
export const MIN_STATE_SECRET_BYTES = 32;

export type StatePayload = { u: string; o: string; n: string; e: number };
export type ClaimAccount = { id: number; login: string; type: string };
export type ClaimPayload = { u: string; o: string; i: number[]; a: ClaimAccount[]; g: { id: number; login: string }; e: number };

function sign(prefix: string, data: string, secret: string): string {
  return createHmac("sha256", secret).update(`${prefix}.${data}`).digest("base64url");
}

function seal(prefix: string, payload: object, secret: string): string {
  const data = Buffer.from(JSON.stringify(payload)).toString("base64url");
  return `${prefix}.${data}.${sign(prefix, data, secret)}`;
}

function open<T>(prefix: string, value: string | null | undefined, secret: string): T | null {
  if (typeof value !== "string" || value.length > 4096) return null;
  const parts = value.split(".");
  if (parts.length !== 3 || parts[0] !== prefix) return null;
  const [, data, sig] = parts;
  if (!/^[A-Za-z0-9_-]+$/.test(data) || !/^[A-Za-z0-9_-]+$/.test(sig)) return null;
  const want = Buffer.from(sign(prefix, data, secret));
  const got = Buffer.from(sig);
  if (got.length !== want.length || !timingSafeEqual(got, want)) return null;
  try {
    return JSON.parse(Buffer.from(data, "base64url").toString("utf8")) as T;
  } catch {
    return null;
  }
}

export function checkStateSecret(secret: string | undefined): string {
  if (!secret || Buffer.byteLength(secret) < MIN_STATE_SECRET_BYTES) {
    throw new Error("GITHUB_STATE_SECRET missing or too short (at least 32 bytes)");
  }
  return secret;
}

export function createInstallState(
  userId: string,
  orgId: string,
  secret: string,
  nowSec: number,
  nonce: string = randomBytes(16).toString("base64url"),
): { state: string; nonce: string } {
  return { state: seal("v1", { u: userId, o: orgId, n: nonce, e: nowSec + STATE_TTL_SEC } satisfies StatePayload, secret), nonce };
}

/** Verifies signature, expiry, `gf_install` cookie nonce, and session user. */
export function verifyInstallState(
  state: string | null | undefined,
  opts: { secret: string; nowSec: number; cookieNonce: string | null | undefined; sessionUserId: string },
): StatePayload | null {
  const p = open<StatePayload>("v1", state, opts.secret);
  if (!p || typeof p.u !== "string" || typeof p.o !== "string" || typeof p.n !== "string" || typeof p.e !== "number") return null;
  if (p.e <= opts.nowSec) return null;
  if (!opts.cookieNonce) return null;
  const a = Buffer.from(p.n);
  const b = Buffer.from(opts.cookieNonce);
  if (a.length !== b.length || !timingSafeEqual(a, b)) return null;
  if (p.u !== opts.sessionUserId) return null;
  return p;
}

export function createClaim(
  userId: string,
  orgId: string,
  accounts: ClaimAccount[],
  github: { id: number; login: string },
  secret: string,
  nowSec: number,
): string {
  const payload: ClaimPayload = { u: userId, o: orgId, i: accounts.map((a) => a.id), a: accounts, g: github, e: nowSec + STATE_TTL_SEC };
  return seal("c1", payload, secret);
}

export function verifyClaim(
  value: string | null | undefined,
  opts: { secret: string; nowSec: number; sessionUserId: string },
): ClaimPayload | null {
  const p = open<ClaimPayload>("c1", value, opts.secret);
  if (!p || typeof p.u !== "string" || typeof p.o !== "string" || !Array.isArray(p.i) || typeof p.e !== "number") return null;
  if (p.e <= opts.nowSec || p.u !== opts.sessionUserId) return null;
  if (!p.i.every((n) => Number.isSafeInteger(n) && n > 0)) return null;
  if (!Array.isArray(p.a)) return null;
  if (!p.g || typeof p.g.id !== "number" || typeof p.g.login !== "string") return null;
  return p;
}

// ---------------------------------------------------------------------------
// Proof of the caller's own write access to one repository (lib/github-access.ts)
// ---------------------------------------------------------------------------

/** `r` is GitFacet's repository id, `b` the page to go back to. */
export type AccessStatePayload = StatePayload & { r: string; b?: string };
export type AccessProofPayload = { u: string; o: string; r: string; g: { id: number; login: string }; e: number };

export const ACCESS_STATE_PREFIX = "a1";

export function createAccessState(
  userId: string,
  orgId: string,
  repoId: string,
  secret: string,
  nowSec: number,
  back?: string | null,
  nonce: string = randomBytes(16).toString("base64url"),
): { state: string; nonce: string } {
  return { state: seal(ACCESS_STATE_PREFIX, { u: userId, o: orgId, r: repoId, ...(back ? { b: back } : {}), n: nonce, e: nowSec + STATE_TTL_SEC } satisfies AccessStatePayload, secret), nonce };
}

/** Verifies signature, expiry, cookie nonce, and session user, like `verifyInstallState`. */
export function verifyAccessState(
  state: string | null | undefined,
  opts: { secret: string; nowSec: number; cookieNonce: string | null | undefined; sessionUserId: string },
): AccessStatePayload | null {
  const p = open<AccessStatePayload>(ACCESS_STATE_PREFIX, state, opts.secret);
  if (!p || typeof p.u !== "string" || typeof p.o !== "string" || typeof p.r !== "string" || typeof p.n !== "string" || typeof p.e !== "number") return null;
  if (p.e <= opts.nowSec || p.u !== opts.sessionUserId || !opts.cookieNonce) return null;
  const a = Buffer.from(p.n);
  const b = Buffer.from(opts.cookieNonce);
  return a.length === b.length && timingSafeEqual(a, b) ? p : null;
}

export function createAccessProof(userId: string, orgId: string, repoId: string, github: { id: number; login: string }, secret: string, nowSec: number): string {
  return seal("p1", { u: userId, o: orgId, r: repoId, g: github, e: nowSec + STATE_TTL_SEC } satisfies AccessProofPayload, secret);
}

/** A proof only counts for the person, workspace and repository it was made for. */
export function verifyAccessProof(
  value: string | null | undefined,
  opts: { secret: string; nowSec: number; userId: string; orgId: string; repoId: string },
): AccessProofPayload | null {
  const p = open<AccessProofPayload>("p1", value, opts.secret);
  if (!p || typeof p.e !== "number" || p.e <= opts.nowSec) return null;
  if (p.u !== opts.userId || p.o !== opts.orgId || p.r !== opts.repoId) return null;
  if (!p.g || typeof p.g.id !== "number" || typeof p.g.login !== "string") return null;
  return p;
}

/** Connecting GitHub leaves the time to choose repositories before using the proof. */
export const ACCOUNT_PROOF_TTL_SEC = 1800;

/** `i` is the GitHub installation whose account the person administers, so every repository in it. */
export type AccountProofPayload = { u: string; o: string; i: number; g: { id: number; login: string }; e: number };

export function createAccountProof(userId: string, orgId: string, installationId: number, github: { id: number; login: string }, secret: string, nowSec: number): string {
  return seal("p2", { u: userId, o: orgId, i: installationId, g: github, e: nowSec + ACCOUNT_PROOF_TTL_SEC } satisfies AccountProofPayload, secret);
}

export function verifyAccountProof(
  value: string | null | undefined,
  opts: { secret: string; nowSec: number; userId: string; orgId: string; installationId: number },
): AccountProofPayload | null {
  const p = open<AccountProofPayload>("p2", value, opts.secret);
  if (!p || typeof p.e !== "number" || p.e <= opts.nowSec) return null;
  if (p.u !== opts.userId || p.o !== opts.orgId || p.i !== opts.installationId) return null;
  if (!p.g || typeof p.g.id !== "number" || typeof p.g.login !== "string") return null;
  return p;
}

/** Ties a commit to what was reviewed (lib/onboarding-bootstrap.ts) without revealing anything about it. */
export const reviewDigest = (content: string, secret: string): string => createHmac("sha256", secret).update(`review.${content}`).digest("base64url");
