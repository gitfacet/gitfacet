import "server-only";
import { API_TOKEN_SECONDS, apiError, apiJson, parseOtpStart, parseOtpVerify } from "@/lib/api-v1-auth";
import { AUTH_IP_HEADER, clientIP } from "@/lib/client-ip";
import { INVITE_ONLY_CODE, INVITE_ONLY_MESSAGE, mayCreateAccount } from "@/lib/enrollment";
import { tooMany } from "@/lib/rate-limit";
import { invalidBody, mintApiToken, readApiBody } from "./api-v1-auth";
import { auth, issuerUrl } from "./auth";
import { query } from "./db";
import { hasPendingEnrollment, hasPendingOrgInvitation } from "./enrollment";
import { rateLimits } from "./rate-limit";

// Sign-up and sign-in by email code for gfct on a machine without a browser. Better Auth makes,
// sends and checks the code and creates the account; the caller gets a control-plane token, never a
// browser session.

/** Validity of a code (emailOTP.expiresIn, lib/server/auth.ts). */
const CODE_SECONDS = 600;

const LIMITS = {
  start: { address: { max: 30, window: 60 }, email: { max: 10, window: 600 } },
  verify: { address: { max: 30, window: 60 }, email: { max: 20, window: 600 } },
};

async function limited(req: Request, step: keyof typeof LIMITS, email: string): Promise<Response | null> {
  for (const [kind, key] of [["address", clientIP(req.headers)], ["email", email]] as const) {
    const decision = await rateLimits().auth.consume(`api-v1:otp:${step}:${kind}:${key}`, LIMITS[step][kind]);
    if (!decision.allowed) {
      const answer = tooMany(decision.retryAfter);
      answer.headers.set("Vary", "Authorization");
      return answer;
    }
  }
  return null;
}

/**
 * Whether `email` may ask for or use a code. Like /sign-up, a new email needs an invitation or an
 * enrollment. An account whose email was never proved counts as new: those are made when someone is
 * invited, and may outlive the invitation.
 */
async function emailStatus(email: string): Promise<"account" | "invited" | "refused"> {
  const [{ rows }, pendingInvitation, pendingEnrollment] = await Promise.all([
    query(`SELECT 1 FROM "user" WHERE lower(email) = $1 AND "emailVerified" = true LIMIT 1`, [email]),
    hasPendingOrgInvitation(email),
    hasPendingEnrollment(email),
  ]);
  if (rows.length) return "account";
  return mayCreateAccount({ pendingInvitation, pendingEnrollment }) ? "invited" : "refused";
}

const inviteOnly = () => apiError(403, INVITE_ONLY_CODE, INVITE_ONLY_MESSAGE);

/** POST /api/v1/auth/otp/start */
export async function startOtp(req: Request): Promise<Response> {
  const body = await readApiBody(req);
  if (!body) return invalidBody();
  const input = parseOtpStart(body);
  if (!input.ok) return apiError(400, input.error, input.message);
  const refused = await limited(req, "start", input.email);
  if (refused) return refused;

  const status = await emailStatus(input.email);
  if (status === "refused") return inviteOnly();
  if (status === "invited" && input.mode === "signin") {
    return apiError(404, "no_account", "This email is invited but has no account yet. Sign up first.");
  }
  await auth().api.sendVerificationOTP({ body: { email: input.email, type: "sign-in" } });
  return apiJson({ sent: true, expires_in: CODE_SECONDS });
}

/** POST /api/v1/auth/otp/verify */
export async function verifyOtp(req: Request): Promise<Response> {
  const body = await readApiBody(req);
  if (!body) return invalidBody();
  const input = parseOtpVerify(body);
  if (!input.ok) return apiError(400, input.error, input.message);
  const refused = await limited(req, "verify", input.email);
  if (refused) return refused;
  if ((await emailStatus(input.email)) === "refused") return inviteOnly();

  // Through the router, not auth().api: a direct call would set the session cookie on our answer.
  const ip = clientIP(req.headers);
  const signedIn = await auth().handler(
    new Request(`${issuerUrl()}/sign-in/email-otp`, {
      method: "POST",
      headers: { "Content-Type": "application/json", ...(ip === "unknown" ? {} : { [AUTH_IP_HEADER]: ip }) },
      body: JSON.stringify({ email: input.email, otp: input.code, ...(input.name ? { name: input.name } : {}) }),
    }),
  );
  if (signedIn.status === 429) return tooMany(Number(signedIn.headers.get("x-retry-after")) || 60);
  if (signedIn.status >= 500) throw new Error(`email code sign-in answered ${signedIn.status}`);
  const result = (await signedIn.json()) as { code?: string; token?: string; user?: { id: string; email: string; name: string } };
  if (result.code === INVITE_ONLY_CODE) return inviteOnly();
  if (!signedIn.ok || !result.token || !result.user) {
    return apiError(400, "invalid_code", "The code is wrong or has expired. Ask for a new one after three wrong attempts.");
  }

  const { internalAdapter } = await auth().$context;
  // Signing in made a browser session. Nobody holds its cookie and nobody should.
  await internalAdapter.deleteSession(result.token);
  const user = { id: result.user.id, email: result.user.email, name: result.user.name };
  // Accounts made at invite time have no name yet (lib/server/session.ts reserveAccount).
  if (!user.name && input.name) {
    await internalAdapter.updateUser(user.id, { name: input.name });
    user.name = input.name;
  }
  const { token, scope, expiresAt } = await mintApiToken(user.id);
  return apiJson({
    access_token: token,
    token_type: "Bearer",
    expires_in: API_TOKEN_SECONDS,
    expires_at: expiresAt.toISOString(),
    scope,
    user,
  });
}
