// `state` signé de l'installation (§4.3.3) et cookie de choix `gf_claim` (§4.3.5).
// Format : v1.<charge base64url>.<HMAC-SHA256 base64url de "v1.<charge>">.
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
    throw new Error("GITHUB_STATE_SECRET absent ou trop court (32 octets au moins)");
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

/** Vérifie signature, échéance, nonce du cookie `gf_install` et utilisateur de la session. */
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
