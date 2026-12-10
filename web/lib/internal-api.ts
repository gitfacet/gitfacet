// Protection for POST /api/internal/repo-token (SEC-07, batches E1 and E2).
import { createHash, timingSafeEqual } from "node:crypto";
import { resolveRepoToken, type RepoTokenDeps } from "./repo-token.ts";

export const MIN_SECRET_LENGTH = 32;
export const MAX_BODY_BYTES = 4096;

const sha = (s: string) => createHash("sha256").update(s, "utf8").digest();

let warned = false;

/**
 * Verifies `Authorization: Bearer <secret>` against the current and previous secret (rotation).
 * Both sides are hashed with SHA-256: always equal length, no length leak. Both comparisons are
 * always performed. A secret shorter than 32 characters disables the route (401 + a single error
 * log line).
 */
export function checkInternalSecret(
  authorization: string | null,
  env: { current?: string; previous?: string },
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
  env: { current?: string; previous?: string },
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
