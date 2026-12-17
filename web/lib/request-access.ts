// "Request access": GitFacet is invite-only during the beta. Visitors leave an email (and,
// optionally, why they are interested); each request is posted to the team's Slack channel.

/** Slack channel that receives the requests (form submissions). */
export const DEFAULT_REQUEST_ACCESS_CHANNEL = "C0CU24RH2P2";

export const REASON_MAX = 2000;
const EMAIL_MAX = 254;

export type AccessRequest = { email: string; reason: string };

export type ParseResult = { ok: true; request: AccessRequest } | { ok: false; error: string };

/** A plausible email address, short enough for any mailbox. */
export function isValidEmail(email: string): boolean {
  return !!email && email.length <= EMAIL_MAX && /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/.test(email);
}

/** Validates the submitted fields. The email is required, the reason optional. */
export function parseAccessRequest(fields: { email?: unknown; reason?: unknown }): ParseResult {
  const email = typeof fields.email === "string" ? fields.email.trim() : "";
  const reason = typeof fields.reason === "string" ? fields.reason.trim() : "";
  if (!isValidEmail(email)) {
    return { ok: false, error: "Enter a valid email address." };
  }
  if (reason.length > REASON_MAX) return { ok: false, error: `Keep it under ${REASON_MAX} characters.` };
  return { ok: true, request: { email, reason } };
}

/**
 * Escapes text for Slack mrkdwn: `&`, `<` and `>` are the only control characters, and escaping
 * them keeps a visitor from writing `<!channel>` or a disguised link into the message.
 */
export function escapeSlack(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** Text of the Slack message for one request. */
export function slackMessage(req: AccessRequest): string {
  const lines = [":wave: *New GitFacet access request*", `*Email:* ${escapeSlack(req.email)}`];
  if (req.reason) {
    const quoted = escapeSlack(req.reason)
      .split("\n")
      .map((l) => `>${l}`)
      .join("\n");
    lines.push("*Why they are interested:*", quoted);
  }
  return lines.join("\n");
}

/**
 * Account creation is offered only to people holding an invitation: a link to join a workspace
 * (`/accept-invitation/<id>`) or a GitFacet enrollment to create one (`/enroll/<id>`) sends them to
 * sign-in or sign-up with that `redirect_url`. The server enforces the rule on its own
 * (lib/server/auth.ts); this only decides what the screens offer.
 */
export function isInvitationRedirect(raw: string | null | undefined): boolean {
  if (!raw) return false;
  try {
    const url = new URL(raw, "http://gitfacet.invalid");
    // A relative path, or an absolute URL whose path is the invitation page (the form's
    // safeRedirect still drops any other origin).
    return /^\/(accept-invitation|enroll)\/[^/]+\/?$/.test(url.pathname) && !raw.startsWith("//");
  } catch {
    return false;
  }
}
