// Control-plane API (/api/v1) authentication, pure logic: who may call what. The server side
// (keys, database) is in lib/server/api-v1-auth.ts.
//
// These routes serve gfct, never a browser page, so the only credential they read is
// `Authorization: Bearer <JWT>`. Cookies are ignored: a page on another site cannot make a visitor's
// browser send this header, which is why no Origin check is needed here. The browser routes
// (/api/org/*) keep theirs.
import { cleanName } from "./workspace-settings.ts";
import { isValidEmail } from "./request-access.ts";

/**
 * What a token may do.
 * - `api`: everything, within the caller's live role in each workspace;
 * - `onboarding`: given to a verified person who belongs to no workspace yet. Enough to create or
 *   join one, nothing else.
 */
export type ApiScope = "api" | "onboarding";

/** What a route asks for. `platform-admin` also needs a live admin role in GitFacet's own workspace. */
export type ApiAccess = ApiScope | "platform-admin";

export type ApiCaller = { id: string; email: string; name: string; scope: ApiScope };

/** Lifetime of a token given after an email code, in seconds. */
export const API_TOKEN_SECONDS = 3600;

/** The `aud` of control-plane tokens: never the Git gateway's (`gfct`) nor a workspace's MCP URL. */
export const apiV1ResourceOf = (origin: string) => `${origin}/api/v1`;

/** Every answer of the API: private to the caller, never stored. */
export function apiAnswer(res: Response): Response {
  res.headers.set("Cache-Control", "no-store");
  res.headers.set("Vary", "Authorization");
  return res;
}

export function apiJson(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return apiAnswer(Response.json(body, { status, headers }));
}

export function apiError(status: number, error: string, message?: string, headers?: Record<string, string>): Response {
  return apiJson({ error, ...(message ? { message } : {}) }, status, headers);
}

export const unauthorized = () => apiError(401, "unauthorized", undefined, { "WWW-Authenticate": "Bearer" });

/** The JWT of the Authorization header, or `null`. */
export function bearerToken(headers: Headers): string | null {
  return /^Bearer ([A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)$/i.exec(headers.get("authorization") ?? "")?.[1] ?? null;
}

/**
 * User and scope named by a token whose signature, issuer, audience and expiry are already checked;
 * `null` when the token must be refused. Two kinds exist:
 * - issued by the OAuth server (`client_id` present): only gfct's own count. Any app can register
 *   itself as an OAuth client, and none of those may act on workspaces. Its `scope` lists OAuth
 *   scopes and says nothing about this API. The OAuth server refuses people without a workspace, so
 *   these get `api`;
 * - issued here after an email code: `scope` is `api` or `onboarding`.
 */
export function tokenIdentity(payload: Record<string, unknown>, cliClientId: string): { userId: string; scope: ApiScope } | null {
  const { sub, scope } = payload;
  if (typeof sub !== "string" || !/^user_[A-Za-z0-9]+$/.test(sub)) return null;
  const clients = [payload.client_id, payload.azp].filter((v) => v !== undefined);
  if (clients.length) return clients.every((c) => c === cliClientId) ? { userId: sub, scope: "api" } : null;
  return scope === "api" || scope === "onboarding" ? { userId: sub, scope } : null;
}

export type ApiAuthDeps = {
  /** The token's claims when its signature, issuer, audience and expiry are right, else `null`. */
  verify(token: string): Promise<Record<string, unknown> | null>;
  /** The user as stored now, with a verified email; `null` otherwise. */
  verifiedUser(userId: string): Promise<{ email: string; name: string } | null>;
  isPlatformAdmin(userId: string): Promise<boolean>;
  cliClientId: string;
};

/** The caller of `req`, or the answer that refuses it. */
export async function authorizeApiRequest(req: Request, access: ApiAccess, deps: ApiAuthDeps): Promise<ApiCaller | Response> {
  const token = bearerToken(req.headers);
  const payload = token && (await deps.verify(token));
  const identity = payload && tokenIdentity(payload, deps.cliClientId);
  const user = identity && (await deps.verifiedUser(identity.userId));
  if (!identity || !user) return unauthorized();
  if (access !== "onboarding" && identity.scope !== "api") {
    return apiError(403, "insufficient_scope", "This sign-in can only create or join a workspace. Sign in again once you belong to one.");
  }
  // Same answer as for a page that does not exist, like /admin.
  if (access === "platform-admin" && !(await deps.isPlatformAdmin(identity.userId))) return apiError(404, "not_found");
  return { id: identity.userId, email: user.email, name: user.name, scope: identity.scope };
}

type Parsed<T> = ({ ok: true } & T) | { ok: false; error: string; message: string };

const invalid = (message: string) => ({ ok: false, error: "invalid_request", message }) as const;

function parseEmailAndName(body: Record<string, unknown>): Parsed<{ email: string; name?: string }> {
  const email = typeof body.email === "string" ? body.email.trim().toLowerCase() : "";
  if (!isValidEmail(email)) return invalid("Enter a valid email address.");
  if (body.name === undefined || body.name === null) return { ok: true, email };
  const name = typeof body.name === "string" ? cleanName(body.name) : null;
  return name ? { ok: true, email, name } : invalid("Enter a name of 1 to 64 characters.");
}

export type OtpMode = "signup" | "signin";

/** Body of POST /auth/otp/start. The name is checked here so that a bad one is refused before a code is sent. */
export function parseOtpStart(body: Record<string, unknown>): Parsed<{ email: string; mode: OtpMode }> {
  const mode = body.mode ?? "signin";
  if (mode !== "signup" && mode !== "signin") return invalid('`mode` must be "signup" or "signin".');
  const fields = parseEmailAndName(body);
  return fields.ok ? { ok: true, email: fields.email, mode } : fields;
}

/** Body of POST /auth/otp/verify. */
export function parseOtpVerify(body: Record<string, unknown>): Parsed<{ email: string; code: string; name?: string }> {
  const fields = parseEmailAndName(body);
  if (!fields.ok) return fields;
  const code = typeof body.code === "string" ? body.code.trim() : "";
  if (!/^\d{6}$/.test(code)) return invalid("The code has 6 digits.");
  return { ...fields, code };
}
