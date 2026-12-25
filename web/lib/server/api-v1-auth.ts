import "server-only";
import { createLocalJWKSet, jwtVerify, type JSONWebKeySet } from "jose";
import { API_TOKEN_SECONDS, apiError, authorizeApiRequest, type ApiAccess, type ApiCaller, type ApiScope } from "@/lib/api-v1-auth";
import { readLimited } from "@/lib/internal-api";
import { apiV1Resource, auth, GFCT_CLIENT_ID, hasActiveWorkspaceMembership, issuerUrl } from "./auth";
import { query } from "./db";
import { isPlatformAdminUser } from "./enrollment";

// Control-plane API (/api/v1): checks bearer tokens against our own issuer's keys (read from the
// database, no HTTP call) and the caller's live rights. Rules: lib/api-v1-auth.ts.

const MAX_BODY_BYTES = 16 * 1024;

/** `null` for anything but a token of ours made for this API: Git gateway and MCP tokens have another `aud`. */
async function verify(token: string): Promise<Record<string, unknown> | null> {
  const keys = createLocalJWKSet((await auth().api.getJwks()) as JSONWebKeySet);
  try {
    return (await jwtVerify(token, keys, { issuer: issuerUrl(), audience: apiV1Resource(), algorithms: ["RS256"], requiredClaims: ["exp"] })).payload;
  } catch {
    return null;
  }
}

async function verifiedUser(userId: string): Promise<{ email: string; name: string } | null> {
  const { rows } = await query<{ email: string; name: string }>(`SELECT email, name FROM "user" WHERE id = $1 AND "emailVerified" = true`, [userId]);
  return rows[0] ?? null;
}

/** Runs `handler`, turning an unexpected failure into a JSON answer that says nothing about it. */
export async function apiRoute(req: Request, handler: () => Promise<Response>): Promise<Response> {
  try {
    return await handler();
  } catch (err) {
    console.error(`api/v1 ${req.method} ${new URL(req.url).pathname}:`, (err as Error).message);
    return apiError(503, "unavailable");
  }
}

/** Runs `handler` for the person the bearer token names, or answers 401, 403 or 404. */
export function withApiCaller(req: Request, access: ApiAccess, handler: (caller: ApiCaller) => Promise<Response>): Promise<Response> {
  return apiRoute(req, async () => {
    const caller = await authorizeApiRequest(req, access, {
      verify,
      verifiedUser,
      isPlatformAdmin: (userId) => isPlatformAdminUser(userId, true),
      cliClientId: GFCT_CLIENT_ID,
    });
    return caller instanceof Response ? caller : handler(caller);
  });
}

/** The JSON object of a request body, or `null` (not JSON, not an object, too large). */
export async function readApiBody(req: Request): Promise<Record<string, unknown> | null> {
  const raw = await readLimited(req, MAX_BODY_BYTES);
  try {
    const body: unknown = raw && JSON.parse(new TextDecoder().decode(raw));
    return body && typeof body === "object" && !Array.isArray(body) ? (body as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

export const invalidBody = () => apiError(400, "invalid_request", "The body must be a JSON object of at most 16 KiB.");

export type ApiTokenJson = { access_token: string; token_type: "Bearer"; expires_in: number; expires_at: string; scope: ApiScope };

/** A control-plane token for someone who just proved their email, or just got their first workspace. */
export async function mintApiToken(userId: string): Promise<ApiTokenJson> {
  const scope = (await hasActiveWorkspaceMembership(userId)) ? "api" : "onboarding";
  const iat = Math.floor(Date.now() / 1000);
  const exp = iat + API_TOKEN_SECONDS;
  const { token } = await auth().api.signJWT({
    body: { payload: { iss: issuerUrl(), aud: apiV1Resource(), sub: userId, scope, iat, exp } },
  });
  return { access_token: token, token_type: "Bearer", expires_in: API_TOKEN_SECONDS, expires_at: new Date(exp * 1000).toISOString(), scope };
}

/**
 * What to add to the answer that puts `caller` in a workspace: a token with full access when theirs
 * was an onboarding one, so that they need no new sign-in; nothing for anyone else.
 */
export async function upgradedAuth(caller: ApiCaller): Promise<{ auth?: ApiTokenJson }> {
  if (caller.scope !== "onboarding") return {};
  try {
    const auth = await mintApiToken(caller.id);
    return auth.scope === "api" ? { auth } : {};
  } catch (err) {
    // The workspace is theirs already: failing now would read as a refusal. They can sign in again.
    console.error("api/v1: token upgrade failed", (err as Error).message);
    return {};
  }
}
