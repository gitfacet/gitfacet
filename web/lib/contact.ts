// "Talk to us" requests from the pricing page (Business plan): input checks and the email the
// team receives in Slack. Pure module, no network: app/(site)/pricing/actions.ts posts it.

export const CONTACT_MESSAGE_MAX = 5000;
const EMAIL_MAX = 254;
// One "@", a dot in the domain, no spaces or angle brackets: enough to reply, the SMTP relay does the rest.
const EMAIL_RE = /^[^\s@<>"]+@[^\s@<>"]+\.[^\s@<>"]+$/;

export type ContactRequest = { email: string; message: string };

export type ContactParse =
  | { ok: true; request: ContactRequest }
  | { ok: false; error: string; field?: "email" | "message" }
  /** The hidden honeypot field was filled in: a bot. Answer as if it worked, send nothing. */
  | { ok: false; spam: true };

const text = (v: FormDataEntryValue | null) => (typeof v === "string" ? v : "");

export function parseContactForm(form: FormData): ContactParse {
  if (text(form.get("website")).trim()) return { ok: false, spam: true };
  const email = text(form.get("email")).trim();
  const message = text(form.get("message")).trim();
  if (!email || email.length > EMAIL_MAX || !EMAIL_RE.test(email)) {
    return { ok: false, field: "email", error: "Enter a valid work email." };
  }
  if (!message) return { ok: false, field: "message", error: "Tell us a few words about why you are interested." };
  if (message.length > CONTACT_MESSAGE_MAX) {
    return { ok: false, field: "message", error: `Keep it under ${CONTACT_MESSAGE_MAX} characters.` };
  }
  return { ok: true, request: { email, message } };
}

/**
 * Escapes text for Slack mrkdwn: `&`, `<` and `>` are the only control characters, and escaping
 * them keeps a visitor from writing `<!channel>` or a disguised link into the message.
 */
export function escapeSlack(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** The Slack message the GitFacet team receives for one request. */
export function contactSlackMessage(req: ContactRequest): string {
  const quoted = escapeSlack(req.message)
    .split("\n")
    .map((l) => `>${l}`)
    .join("\n");
  return [
    ":briefcase: *Business plan: talk to us*",
    `*Email:* ${escapeSlack(req.email)}`,
    "*Why they are interested:*",
    quoted,
    "_Promised a reply within 24 hours to schedule a call._",
  ].join("\n");
}
