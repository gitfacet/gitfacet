// Transactional email over SMTP (Resend's relay by default): configuration and message bodies.
// Pure module, no network: lib/server/mailer.ts does the sending.

export type SmtpConfig = {
  host: string;
  port: number;
  /** Implicit TLS (465, 2465). Other ports upgrade with STARTTLS, which is then required. */
  secure: boolean;
  user: string;
  password: string;
  from: string;
};

export const RESEND_SMTP_HOST = "smtp.resend.com";

/**
 * SMTP settings from the environment, or null when SMTP_PASSWORD is unset (SMTP disabled).
 * Defaults target Resend: host smtp.resend.com, port 465, user "resend"; the password is a Resend
 * API key. EMAIL_FROM is required once SMTP is enabled: Resend rejects unverified sender domains.
 */
// Quoted names: infra/tests/service-env.py finds the variables the web image reads by their "NAME" literals.
export function smtpConfig(env: Record<string, string | undefined> = process.env): SmtpConfig | null {
  const password = env["SMTP_PASSWORD"];
  if (!password) return null;
  const from = env["EMAIL_FROM"]?.trim();
  if (!from) throw new Error("configuration: EMAIL_FROM is required when SMTP_PASSWORD is set");
  const port = env["SMTP_PORT"] ? Number(env["SMTP_PORT"]) : 465;
  if (!Number.isInteger(port) || port <= 0 || port > 65535) throw new Error("configuration: SMTP_PORT is not a valid port");
  return {
    host: env["SMTP_HOST"]?.trim() || RESEND_SMTP_HOST,
    port,
    secure: port === 465 || port === 2465,
    user: env["SMTP_USER"]?.trim() || "resend",
    password,
    from,
  };
}

export type EmailMessage = { subject: string; text: string; html: string };

const escapeHtml = (s: string) =>
  s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

function layout(paragraphs: string[], highlight?: string, link?: { href: string; label: string }): string {
  const body = paragraphs.map((p) => `<p style="margin:0 0 16px">${escapeHtml(p)}</p>`).join("");
  const code = highlight
    ? `<p style="margin:0 0 16px;font-size:28px;font-weight:600;letter-spacing:6px;font-family:ui-monospace,Menlo,monospace">${escapeHtml(highlight)}</p>`
    : "";
  const button = link
    ? `<p style="margin:0 0 16px"><a href="${escapeHtml(link.href)}" style="display:inline-block;padding:10px 18px;background:#111;color:#fff;border-radius:6px;text-decoration:none">${escapeHtml(link.label)}</a></p>`
    : "";
  return `<!DOCTYPE html><html lang="en"><body style="font-family:-apple-system,Segoe UI,Helvetica,Arial,sans-serif;font-size:15px;line-height:1.5;color:#111;max-width:520px;margin:0 auto;padding:24px">${body}${code}${button}</body></html>`;
}

export type OtpKind = "sign-in" | "email-verification" | "forget-password" | (string & {});

/** One-time code email: sign-in, email verification or password reset. */
export function otpEmail(appName: string, kind: OtpKind, otp: string, expiresMinutes: number): EmailMessage {
  const [subject, intro] =
    kind === "sign-in"
      ? [`Your ${appName} sign-in code`, `Use this code to sign in to ${appName}:`]
      : kind === "forget-password"
        ? [`Reset your ${appName} password`, `Use this code to reset your ${appName} password:`]
        : [`Verify your email for ${appName}`, `Use this code to verify your email address for ${appName}:`];
  const outro = `The code expires in ${expiresMinutes} minutes. If you didn't request it, you can ignore this email.`;
  return {
    subject,
    text: `${intro}\n\n${otp}\n\n${outro}\n`,
    html: layout([intro], otp).replace("</body>", `<p style="margin:0;color:#666">${escapeHtml(outro)}</p></body>`),
  };
}

/** Workspace invitation email. */
export function invitationEmail(
  appName: string,
  invite: { link: string; inviter: string; organization: string; role: string; expiresDays: number },
): EmailMessage {
  const lead = `${invite.inviter} invited you to join the ${invite.organization} workspace on ${appName} as ${invite.role}.`;
  const outro = `The invitation expires in ${invite.expiresDays} days. If you weren't expecting it, you can ignore this email.`;
  return {
    subject: `${invite.inviter} invited you to ${invite.organization} on ${appName}`,
    text: `${lead}\n\nAccept the invitation: ${invite.link}\n\n${outro}\n`,
    html: layout([lead], undefined, { href: invite.link, label: "Accept invitation" }).replace(
      "</body>",
      `<p style="margin:0;color:#666">${escapeHtml(outro)}</p></body>`,
    ),
  };
}

/** GitFacet enrollment email: the link lets the client create an account and their workspace. */
export function enrollmentEmail(appName: string, enroll: { link: string; inviter: string; expiresDays: number }): EmailMessage {
  const lead = `${enroll.inviter} invited you to ${appName}. Create your account and set up your organization's workspace.`;
  const outro = `The link works once, for this email address, and expires in ${enroll.expiresDays} days. If you weren't expecting it, you can ignore this email.`;
  return {
    subject: `You're invited to ${appName}`,
    text: `${lead}\n\nGet started: ${enroll.link}\n\n${outro}\n`,
    html: layout([lead], undefined, { href: enroll.link, label: "Create your workspace" }).replace(
      "</body>",
      `<p style="margin:0;color:#666">${escapeHtml(outro)}</p></body>`,
    ),
  };
}
