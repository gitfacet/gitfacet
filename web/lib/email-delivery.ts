// Transactional email delivery (sign-in codes, email verification, invitations).
//
// `sendEmail` from @better-auth/infra never throws: a refused request (invalid API key, unknown
// template, quota) comes back as `{ success: false, error }`. Better Auth also sends these emails
// in the background and always answers "sent" to the browser, so an ignored result means nobody
// ever learns that the email was not sent. Every failure is therefore logged with its reason and
// thrown (Better Auth logs the thrown error too).

/** What `sendEmail` resolves to: `{ success, error?, messageId? }`, checked at run time. */
export type SendResult = unknown;

/** "alice@example.com" -> "a***@example.com": enough to find the person, not their full address. */
export function maskEmail(to: string): string {
  const at = to.lastIndexOf("@");
  return at > 0 ? `${to[0]}***${to.slice(at)}` : "***";
}

/** Log line and error for a refused or failed email. Never includes the code, link or full address. */
export function emailFailure(what: string, to: string, reason: string): Error {
  const message = `email not sent: ${what} to ${maskEmail(to)}: ${reason}`;
  console.error(`[email] ${message}`);
  return new Error(message);
}

/**
 * Sends through Better Auth Infrastructure when `apiKey` is set and checks the answer. Without a
 * key: logged in development (codes and links show in the server output), refused in production
 * unless `logEmails` (the local Docker harness).
 */
export async function deliverEmail(
  opts: { what: string; to: string; devLine: string; apiKey?: string; production: boolean; logEmails: boolean },
  send: () => Promise<SendResult>,
): Promise<void> {
  const { what, to, devLine } = opts;
  if (opts.apiKey) {
    let result: SendResult;
    try {
      result = await send();
    } catch (e) {
      throw emailFailure(what, to, e instanceof Error ? e.message : String(e));
    }
    const r = (result ?? {}) as { success?: unknown; error?: unknown };
    if (r.success !== true) throw emailFailure(what, to, typeof r.error === "string" && r.error ? r.error : "unexpected answer from the email service");
    return;
  }
  if (opts.production && !opts.logEmails) throw emailFailure(what, to, "BETTER_AUTH_API_KEY is missing");
  console.info(`[dev email] ${what} to ${to}: ${devLine}`);
}
