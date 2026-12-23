export type InviteRole = "org:member" | "org:admin";
export type SkipReason = "member" | "pending" | "duplicate";
export type InviteOutcome = { sent: string[]; skipped: { email: string; reason: SkipReason }[] };

const ERRORS: Record<string, string> = {
  not_admin: "Only workspace admins can invite people.",
  bad_origin: "Request refused (unexpected origin).",
  no_email: "Enter at least one email address.",
  invalid_role: "Unknown role.",
  unavailable: "The invitation service isn't responding. Try again in a moment.",
};

/** Invites people to the workspace. `notify: false` makes the invitations without emailing them. Never throws. */
export async function postInvitations(body: { emails: string[]; role: InviteRole; notify: boolean }): Promise<({ ok: true } & InviteOutcome) | { ok: false; message: string }> {
  let res: Response;
  try {
    res = await fetch("/api/org/invitations", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  } catch {
    return { ok: false, message: "Couldn't reach the server. Check your connection." };
  }
  const data = (await res.json().catch(() => ({}))) as Partial<InviteOutcome> & { error?: string; invalid?: string[]; max?: number };
  if (res.ok) return { ok: true, sent: data.sent ?? [], skipped: data.skipped ?? [] };
  if (data.error === "invalid_email" && data.invalid) return { ok: false, message: `Invalid address${data.invalid.length > 1 ? "es" : ""}: ${data.invalid.join(", ")}` };
  if (data.error === "too_many") return { ok: false, message: `You can add at most ${data.max} people at once.` };
  return { ok: false, message: ERRORS[data.error ?? ""] ?? (body.notify ? "Sending failed. Please try again." : "Adding failed. Please try again.") };
}

/** Emails one person an invitation to join the workspace as a plain member. `null` once it is sent, else what went wrong. */
export async function inviteOne(email: string): Promise<string | null> {
  const r = await postInvitations({ emails: [email], role: "org:member", notify: true });
  if (!r.ok) return r.message;
  if (r.sent.length) return null;
  return r.skipped[0]?.reason === "member" ? `${email} is already a member of the workspace. Link their account instead.` : `${email} already has a pending invitation.`;
}
