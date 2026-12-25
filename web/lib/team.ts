// A workspace's team: readable by any member, invitations by `org:admin` only, always scoped
// to the active organization. Better Auth sits behind the TeamClient interface.
import { checkOrigin, isAdmin, type ApiResult, type OrgSession } from "./org.ts";

export type Role = "org:member" | "org:admin";
export const ROLES: Role[] = ["org:member", "org:admin"];

/** `owner`: the workspace's owner (Better Auth's creator role), shown as an admin; their role can't be changed here. */
export type Member = { userId: string; name: string; email: string | null; emailVerified?: boolean; role: string; owner?: boolean; imageUrl: string | null };
/** `userId`: the account made for this email when it was invited, or the one it already had. */
export type Invitation = { id: string; email: string; role: string; createdAt: number; userId?: string };
export type Team = { members: Member[]; invitations: Invitation[] };

export interface TeamClient {
  listMembers(orgId: string): Promise<Member[]>;
  /** Pending invitations only. */
  listInvitations(orgId: string): Promise<Invitation[]>;
  /** `notify: false` makes the same pending invitation without emailing it. */
  invite(orgId: string, inviterUserId: string, email: string, role: Role, notify: boolean): Promise<"ok" | "duplicate">;
  /**
   * Makes sure `email` has an account, so the repositories can name its id (`sub`) from the start. A new one
   * is empty and unverified: whoever proves the email at sign-in (code or Google) takes it over.
   */
  reserveAccount(email: string): Promise<void>;
  revoke(orgId: string, invitationId: string, requestingUserId: string): Promise<void>;
  /** Sets a member's workspace role. The member must belong to `orgId`. */
  setRole(orgId: string, userId: string, role: Role): Promise<void>;
  /** Ends a person's membership of `orgId`. Their account and other workspaces stay. */
  remove(orgId: string, userId: string): Promise<void>;
}

export type TeamCtx = { session: OrgSession | null; origin: string | null; appUrl: string | undefined };

export const MAX_INVITES = 20;
const EMAIL_RE = /^[^\s@<>(),;:"[\]]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$/;

const err = (status: number, error: string, extra: Record<string, unknown> = {}): ApiResult => ({
  status,
  body: { error, ...extra },
});

function guard(ctx: TeamCtx): ApiResult | null {
  if (!checkOrigin(ctx.origin, ctx.appUrl)) return err(403, "bad_origin");
  if (!ctx.session?.orgId) return err(403, "forbidden");
  if (!isAdmin(ctx.session)) return err(403, "not_admin");
  return null;
}

/** Splits free-form input (commas, semicolons, spaces, new lines). */
export function splitEmails(raw: string): string[] {
  return raw
    .split(/[\s,;]+/)
    .map((e) => e.trim().replace(/^<|>$/g, "").toLowerCase())
    .filter(Boolean);
}

export const isEmail = (e: string) => e.length <= 254 && EMAIL_RE.test(e);

export async function getTeam(session: OrgSession | null, client: TeamClient): Promise<ApiResult> {
  if (!session?.orgId) return err(403, "forbidden");
  const [members, invitations] = await Promise.all([client.listMembers(session.orgId), client.listInvitations(session.orgId)]);
  return { status: 200, body: { members, invitations } satisfies Team };
}

/** `sent`: the invitations made, emailed or not (`notify` in the request). */
export type InviteResult = { sent: string[]; skipped: { email: string; reason: "member" | "pending" | "duplicate" }[] };

export async function inviteMembers(ctx: TeamCtx, body: unknown, client: TeamClient): Promise<ApiResult> {
  const g = guard(ctx);
  if (g) return g;
  const b = body as { emails?: unknown; role?: unknown; notify?: unknown } | null;
  const role = b?.role ?? "org:member";
  if (typeof role !== "string" || !ROLES.includes(role as Role)) return err(400, "invalid_role");
  const notify = b?.notify ?? true;
  if (typeof notify !== "boolean") return err(400, "invalid_request");
  const raw = Array.isArray(b?.emails) ? b.emails : typeof b?.emails === "string" ? [b.emails] : null;
  if (!raw || raw.some((e) => typeof e !== "string")) return err(400, "invalid_request");
  const emails = [...new Set((raw as string[]).flatMap(splitEmails))];
  if (emails.length === 0) return err(400, "no_email");
  if (emails.length > MAX_INVITES) return err(400, "too_many", { max: MAX_INVITES });
  const invalid = emails.filter((e) => !isEmail(e));
  if (invalid.length) return err(400, "invalid_email", { invalid });

  const { orgId, userId } = ctx.session!;
  const [members, pending] = await Promise.all([client.listMembers(orgId!), client.listInvitations(orgId!)]);
  const memberEmails = new Set(members.map((m) => m.email?.toLowerCase()).filter(Boolean));
  const pendingEmails = new Set(pending.map((i) => i.email.toLowerCase()));

  const out: InviteResult = { sent: [], skipped: [] };
  for (const email of emails) {
    if (memberEmails.has(email)) out.skipped.push({ email, reason: "member" });
    else if (pendingEmails.has(email)) out.skipped.push({ email, reason: "pending" });
    else if ((await client.invite(orgId!, userId, email, role as Role, notify)) === "duplicate") out.skipped.push({ email, reason: "duplicate" });
    else {
      await client.reserveAccount(email);
      out.sent.push(email);
    }
  }
  return { status: 200, body: out };
}

export async function revokeInvitation(ctx: TeamCtx, id: string, client: TeamClient): Promise<ApiResult> {
  const g = guard(ctx);
  if (g) return g;
  // Better Auth ids (24 alphanumerics, lib/server/auth.ts); older ones may carry a prefix.
  if (!/^[A-Za-z0-9_]{1,64}$/.test(id)) return err(404, "not_found");
  const { orgId, userId } = ctx.session!;
  // The invitation must belong to the active organization.
  const pending = await client.listInvitations(orgId!);
  if (!pending.some((i) => i.id === id)) return err(404, "not_found");
  await client.revoke(orgId!, id, userId);
  return { status: 200, body: { ok: true } };
}

/**
 * Makes a member a workspace admin or a plain member. Admins only; not on yourself (so a workspace
 * always keeps the admin doing it) and never on the owner.
 */
export async function changeMemberRole(ctx: TeamCtx, userId: string, body: unknown, client: TeamClient): Promise<ApiResult> {
  const g = guard(ctx);
  if (g) return g;
  const role = (body as { role?: unknown } | null)?.role;
  if (typeof role !== "string" || !ROLES.includes(role as Role)) return err(400, "invalid_role");
  const { orgId, userId: me } = ctx.session!;
  if (userId === me) return err(400, "own_role");
  // The member must belong to the active organization.
  const target = (await client.listMembers(orgId!)).find((m) => m.userId === userId);
  if (!target) return err(404, "not_found");
  if (target.owner) return err(403, "owner");
  if (target.role !== role) await client.setRole(orgId!, userId, role as Role);
  return { status: 200, body: { ok: true, role } };
}

/**
 * Takes a member out of the workspace. Admins only; not yourself (so a workspace always keeps the
 * admin doing it) and never the owner.
 */
export async function removeMember(ctx: TeamCtx, userId: string, client: TeamClient): Promise<ApiResult> {
  const g = guard(ctx);
  if (g) return g;
  const { orgId, userId: me } = ctx.session!;
  if (userId === me) return err(400, "own_membership");
  // The member must belong to the active organization.
  const target = (await client.listMembers(orgId!)).find((m) => m.userId === userId);
  if (!target) return err(404, "not_found");
  if (target.owner) return err(403, "owner");
  await client.remove(orgId!, userId);
  return { status: 200, body: { ok: true } };
}
