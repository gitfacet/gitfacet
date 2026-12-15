// Transactional email delivery (sign-in codes, email verification, invitations): which service
// sends, and what happens when it refuses. Pure module (no network, no "server-only"), so that
// node --test covers it; lib/server/auth.ts passes the real senders.
//
// Better Auth sends these emails in the background and always answers "code sent" to the browser
// (no account enumeration), so a failure that is not logged here is seen by nobody. Every failure
// is therefore logged on the server with its reason (recipient masked, never the code or link)
// and thrown (Better Auth logs the thrown error too). Two traps this guards against:
// - `sendEmail` from @better-auth/infra never throws: a refused request (invalid API key, plan
//   without email) comes back as `{ success: false, error }`;
// - with SMTP on, a refused SMTP send is final: it never falls back to Better Auth Infrastructure,
//   so a Resend failure cannot hide behind a second service that fails silently.

/** Which service sends, first match wins. */
export type EmailBackend = "smtp" | "better-auth" | "none";

export function emailBackend(opts: { smtp: boolean; betterAuthApiKey?: string }): EmailBackend {
  if (opts.smtp) return "smtp";
  if (opts.betterAuthApiKey) return "better-auth";
  return "none";
}

/** "alice@example.com" -> "a***@example.com": enough to find the person, not their full address. */
export function maskEmail(to: string): string {
  const at = to.lastIndexOf("@");
  return at > 0 ? `${to[0]}***${to.slice(at)}` : "***";
}

const EMAIL_RE = /[^\s<>"'(),;:]+@[^\s<>"'(),;:]+\.[^\s<>"'(),;:]+/g;

/** A service's error text, safe for the log: addresses masked, the code or link removed, bounded. */
export function safeReason(reason: string, secret?: string): string {
  let r = reason.replace(/\s+/g, " ").trim() || "unknown error";
  if (secret) r = r.split(secret).join("[redacted]");
  r = r.replace(EMAIL_RE, (m) => maskEmail(m));
  return r.length > 300 ? `${r.slice(0, 300)}…` : r;
}

/** Logs and returns the error for a refused or failed email. Never includes the code, link or full address. */
export function emailFailure(what: string, to: string, reason: string, secret?: string): Error {
  const message = `email not sent: ${what} to ${maskEmail(to)}: ${safeReason(reason, secret)}`;
  console.error(`[email] ${message}`);
  return new Error(message);
}

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export type DeliveryOptions = {
  /** What is sent, for the log ("sign-in code", "invitation"). */
  what: string;
  to: string;
  /** The code or link: printed in development only, redacted from any logged reason. */
  devLine: string;
  backend: EmailBackend;
  production: boolean;
  /** GITFACET_LOG_EMAILS=1: the local Docker harness prints codes instead of sending them. */
  logEmails: boolean;
};

export type Senders = {
  /** Resend SMTP relay (lib/server/mailer.ts): resolves when the relay accepted the message. */
  smtp: () => Promise<unknown>;
  /** @better-auth/infra sendEmail: resolves `{ success, error?, messageId? }`, checked at run time. */
  betterAuth: () => Promise<unknown>;
};

export async function deliverEmail(opts: DeliveryOptions, send: Senders): Promise<void> {
  const { what, to, devLine } = opts;
  if (opts.backend === "smtp") {
    try {
      await send.smtp();
    } catch (e) {
      throw emailFailure(what, to, `Resend SMTP relay: ${errorText(e)}`, devLine);
    }
    return;
  }
  if (opts.backend === "better-auth") {
    let result: unknown;
    try {
      result = await send.betterAuth();
    } catch (e) {
      throw emailFailure(what, to, `Better Auth Infrastructure: ${errorText(e)}`, devLine);
    }
    const r = (result ?? {}) as { success?: unknown; error?: unknown };
    if (r.success !== true) {
      const reason = typeof r.error === "string" && r.error ? r.error : "unexpected answer";
      throw emailFailure(what, to, `Better Auth Infrastructure: ${reason}`, devLine);
    }
    return;
  }
  if (opts.production && !opts.logEmails) {
    throw emailFailure(what, to, "neither SMTP_PASSWORD (Resend) nor BETTER_AUTH_API_KEY is set");
  }
  console.info(`[dev email] ${what} to ${to}: ${devLine}`);
}
