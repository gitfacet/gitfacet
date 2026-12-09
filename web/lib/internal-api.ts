// Protection de POST /api/internal/repo-token (SEC-07, lots E1 et E2).
import { createHash, timingSafeEqual } from "node:crypto";
import { resolveRepoToken, type RepoTokenDeps } from "./repo-token.ts";

export const MIN_SECRET_LENGTH = 32;
export const MAX_BODY_BYTES = 4096;

const sha = (s: string) => createHash("sha256").update(s, "utf8").digest();

let warned = false;

/**
 * Vérifie `Authorization: Bearer <secret>` contre le secret courant et le précédent (rotation).
 * Les deux côtés sont réduits à leur empreinte SHA-256 : longueurs toujours égales, aucune fuite
 * de longueur. Les deux comparaisons sont toujours faites. Un secret de moins de 32 caractères
 * désactive la route (401 + une ligne d'erreur, une seule fois).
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
      log("repo-token: INTERNAL_API_SECRET absent ou trop court (32 caractères au moins) : route désactivée");
    }
    return false;
  }
  const got = sha(authorization ?? "");
  const okCurrent = timingSafeEqual(got, sha(`Bearer ${current}`));
  const previous = env.previous ?? "";
  const okPrevious = previous.length >= MIN_SECRET_LENGTH && timingSafeEqual(got, sha(`Bearer ${previous}`));
  return okCurrent || okPrevious;
}

/** Pour les tests : réarme l'avertissement « secret trop court ». */
export function resetInternalWarning(): void {
  warned = false;
}

const NO_STORE = { "Cache-Control": "no-store" };
const json = (body: unknown, status: number) => Response.json(body, { status, headers: NO_STORE });

/** Lit au plus `limit` octets ; `null` si le corps dépasse. */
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

/** Traitement complet de la route, dépendances injectées. */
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
