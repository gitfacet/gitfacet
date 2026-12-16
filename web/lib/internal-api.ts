// Protection for POST /api/internal/repo-token (SEC-07, batches E1 and E2).
import { createHash, createHmac, timingSafeEqual } from "node:crypto";
import { resolveRepoToken, type RepoTokenDeps } from "./repo-token.ts";

export const MIN_SECRET_LENGTH = 32;
export const MAX_BODY_BYTES = 4096;
export const SIGNATURE_WINDOW_SECONDS = 60;
const REPLAY_CACHE_LIMIT = 10_000;

const seenRequests = new Map<string, number>();

const sha = (s: string | Uint8Array) => createHash("sha256").update(s).digest();

function canonicalRequest(req: Request, timestamp: string, nonce: string, body: Uint8Array): string {
  const url = new URL(req.url);
  return `${req.method.toUpperCase()}\n${url.pathname}${url.search}\n${timestamp}\n${nonce}\n${createHash("sha256").update(body).digest("hex")}`;
}

function macMatches(secret: string, canonical: string, signature: string): boolean {
  if (!/^sha256=[0-9a-f]{64}$/.test(signature)) return false;
  const got = Buffer.from(signature.slice(7), "hex");
  const want = createHmac("sha256", secret).update(canonical, "utf8").digest();
  return got.length === want.length && timingSafeEqual(got, want);
}

function checkRequestSignature(req: Request, body: Uint8Array, env: InternalApiEnv): boolean {
  const timestamp = req.headers.get("x-gitfacet-timestamp");
  const nonce = req.headers.get("x-gitfacet-nonce");
  const signature = req.headers.get("x-gitfacet-signature");
  if (!timestamp && !nonce && !signature) return env.signingRequired === false;
  if (
    !timestamp ||
    !nonce ||
    !signature ||
    !/^[0-9]{1,12}$/.test(timestamp) ||
    !/^[A-Za-z0-9_-]{1,128}$/.test(nonce)
  ) return false;
  const ts = Number(timestamp);
  const now = Math.floor(Date.now() / 1000);
  if (!Number.isSafeInteger(ts) || Math.abs(now - ts) > SIGNATURE_WINDOW_SECONDS) return false;
  const canonical = canonicalRequest(req, timestamp, nonce, body);
  const secrets = [env.current, env.previous].filter((s): s is string => !!s && s.length >= MIN_SECRET_LENGTH);
  const valid = secrets.some((secret) => macMatches(secret, canonical, signature));
  if (!valid) return false;
  const replayKey = `${timestamp}:${nonce}`;
  const cutoff = now - SIGNATURE_WINDOW_SECONDS;
  for (const [key, seenAt] of seenRequests) if (seenAt < cutoff) seenRequests.delete(key);
  if (seenRequests.has(replayKey)) return false;
  if (seenRequests.size >= REPLAY_CACHE_LIMIT) {
    const oldest = seenRequests.keys().next().value;
    if (oldest) seenRequests.delete(oldest);
  }
  seenRequests.set(replayKey, ts);
  return true;
}

export type InternalApiEnv = { current?: string; previous?: string; signingRequired?: boolean };

let warned = false;

/**
 * Verifies `Authorization: Bearer <secret>` against the current and previous secret (rotation).
 * Both sides are hashed with SHA-256: always equal length, no length leak. Both comparisons are
 * always performed. A secret shorter than 32 characters disables the route (401 + a single error
 * log line).
 */
export function checkInternalSecret(
  authorization: string | null,
  env: InternalApiEnv,
  log: (msg: string) => void = (m) => console.error(m),
): boolean {
  const current = env.current ?? "";
  if (current.length < MIN_SECRET_LENGTH) {
    if (!warned) {
      warned = true;
      log("repo-token: INTERNAL_API_SECRET missing or too short (at least 32 characters): route disabled");
    }
    return false;
  }
  const got = sha(authorization ?? "");
  const okCurrent = timingSafeEqual(got, sha(`Bearer ${current}`));
  const previous = env.previous ?? "";
  const okPrevious = previous.length >= MIN_SECRET_LENGTH && timingSafeEqual(got, sha(`Bearer ${previous}`));
  return okCurrent || okPrevious;
}

/** For tests: re-arms the "secret too short" warning. */
export function resetInternalWarning(): void {
  warned = false;
  seenRequests.clear();
}

/** Parses INTERNAL_API_SIGNING_REQUIRED consistently with the Rust gateway. */
export function parseSigningRequired(value: string | undefined): boolean {
  const normalized = value?.trim().toLowerCase();
  return normalized !== "0" && normalized !== "false" && normalized !== "off";
}

const NO_STORE = { "Cache-Control": "no-store" };
const json = (body: unknown, status: number) => Response.json(body, { status, headers: NO_STORE });

/** Reads at most `limit` bytes; returns `null` if the body exceeds the limit. */
export async function readLimited(req: Request, limit: number): Promise<Uint8Array | null> {
  const declared = Number(req.headers.get("content-length") ?? "0");
  if (Number.isFinite(declared) && declared > limit) return null;
  if (!req.body) return new Uint8Array();
  const reader = req.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > limit) {
      await reader.cancel().catch(() => {});
      return null;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(size);
  let off = 0;
  for (const c of chunks) {
    out.set(c, off);
    off += c.byteLength;
  }
  return out;
}

/** Full route handler, with injected dependencies. */
export async function handleRepoTokenRequest(
  req: Request,
  deps: RepoTokenDeps,
  env: InternalApiEnv,
): Promise<Response> {
  if (!checkInternalSecret(req.headers.get("authorization"), env)) {
    return json({ error: "unauthorized" }, 401);
  }
  const type = (req.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase();
  if (type !== "application/json") {
    return json({ error: "invalid_request", detail: "content-type must be application/json" }, 400);
  }
  const raw = await readLimited(req, MAX_BODY_BYTES);
  if (!raw) return json({ error: "invalid_request", detail: "body too large (4 KiB max)" }, 400);
  if (!checkRequestSignature(req, raw, env)) return json({ error: "unauthorized" }, 401);
  let body: unknown;
  try {
    body = JSON.parse(new TextDecoder().decode(raw));
  } catch {
    return json({ error: "invalid_request", detail: "body must be JSON" }, 400);
  }
  if (!body || typeof body !== "object" || Array.isArray(body)) {
    return json({ error: "invalid_request", detail: "body must be a JSON object" }, 400);
  }
  const res = await resolveRepoToken(body as Record<string, unknown>, deps);
  return json(res.body, res.status);
}
