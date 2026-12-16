// The people of a workspace next to what each repository knows about them: the workspace's members and
// invitations merged with each repository's directory (`.org/identities.yaml`). Pure. Matching follows
// the gateway (server/crates/acl/src/directory.rs), so the page never shows access it would refuse.
import { MAX_NAME, NAME_RE, SERVICE_PREFIX, type Identity, type DirectoryChange, type IdentityRequest } from "./identities.ts";
import type { Invitation, Member } from "./team.ts";

/**
 * How a directory entry recognizes someone of the workspace:
 * - `linked`: bound to this member's account;
 * - `email`: by this member's verified email;
 * - `waiting`: names the email of an invitation, not accepted yet.
 */
export type LinkState = "linked" | "email" | "waiting";

export type RepoPerson = { name: string; admin: boolean; state: LinkState };
export type PersonRow = {
  key: string;
  member: Member | null;
  invitation: Invitation | null;
  /** Who they are in each repository, by repository id. No entry: that repository doesn't list them. */
  identities: Record<string, RepoPerson>;
};

/** A repository whose directory the reader may see. */
export type RepoDirectory = { id: string; identities: Identity[] };

const trim = (iss: string) => iss.replace(/\/+$/, "");
const issuerMatches = (i: Identity, issuer: string) => !i.iss || trim(i.iss) === trim(issuer);

/** The entry that recognizes `m`: bound to their account, else unbound with their verified email. */
export function identityOf(m: Pick<Member, "userId" | "email" | "emailVerified">, identities: Identity[], issuer: string): Identity | null {
  const people = identities.filter((i) => i.type === "user" && issuerMatches(i, issuer));
  const bound = people.find((i) => i.sub === m.userId);
  if (bound) return bound;
  const email = m.emailVerified ? m.email?.toLowerCase() : undefined;
  return (email && people.find((i) => !i.sub && i.email === email)) || null;
}

/**
 * One row per person of the workspace: members, then invitations. Entries that match neither (someone
 * never invited, or bound to an account elsewhere) aren't managed by this workspace and are left out.
 */
export function mergePeople(team: { members: Member[]; invitations: Invitation[] }, repos: RepoDirectory[], issuer: string): PersonRow[] {
  const rows: PersonRow[] = [
    ...team.members.map((m): PersonRow => ({ key: m.userId, member: m, invitation: null, identities: {} })),
    ...team.invitations.map((inv): PersonRow => ({ key: inv.id, member: null, invitation: inv, identities: {} })),
  ];
  for (const repo of repos) {
    const left = new Map(repo.identities.filter((i) => i.type === "user").map((i) => [i.name, i]));
    for (const row of rows) {
      const email = row.invitation?.email.toLowerCase();
      const userId = row.invitation?.userId;
      const i = row.member
        ? identityOf(row.member, [...left.values()], issuer)
        : [...left.values()].find((x) => issuerMatches(x, issuer) && (x.sub ? !!userId && x.sub === userId : x.email === email));
      if (!i) continue;
      left.delete(i.name);
      row.identities[repo.id] = { name: i.name, admin: i.admin, state: !row.member ? "waiting" : i.sub ? "linked" : "email" };
    }
  }
  return rows;
}

/** A free directory name for a member, from their email or name. */
export function suggestName(m: Pick<Member, "name" | "email">, taken: string[]): string {
  const slug = (raw: string) =>
    raw
      .normalize("NFD")
      .replace(/[̀-ͯ]/g, "")
      .toLowerCase()
      .replace(/[^a-z0-9._-]+/g, "-")
      .replace(/^[^a-z0-9]+|[^a-z0-9]+$/g, "")
      .slice(0, MAX_NAME - 4);
  let base = slug(m.email?.split("@")[0] ?? "") || slug(m.name);
  if (!NAME_RE.test(base) || base.startsWith(SERVICE_PREFIX)) base = "member";
  if (!taken.includes(base)) return base;
  for (let n = 2; ; n++) if (!taken.includes(`${base}-${n}`)) return `${base}-${n}`;
}

/**
 * The change adding a member of the workspace to a directory. The browser only names the member: the
 * account and its email come from the workspace's own member list. `null` if they aren't a member.
 */
/**
 * Fills in the account of each person added by email, when this workspace knows it: a member with that
 * verified email, or a pending invitation (which made the account, lib/team.ts). Anyone else stays an
 * email-only entry. Never reads an account from the request.
 */
export function bindAccounts<C extends Extract<DirectoryChange, { action: "add_user" | "add_users" }>>(change: C, team: { members: Member[]; invitations: Invitation[] }, issuer: string): C {
  const byEmail = new Map<string, string>();
  for (const inv of team.invitations) if (inv.userId) byEmail.set(inv.email.toLowerCase(), inv.userId);
  for (const m of team.members) if (m.email && m.emailVerified) byEmail.set(m.email.toLowerCase(), m.userId);
  const bind = <P extends { email: string; account?: unknown }>(p: P): P => {
    const { account: _fromRequest, ...rest } = p; // only ever the server's
    const sub = byEmail.get(p.email.toLowerCase());
    return (sub ? { ...rest, account: { sub, ...(issuer ? { iss: issuer } : {}) } } : rest) as P;
  };
  return (change.action === "add_users" ? { ...change, people: change.people.map(bind) } : bind(change)) as C;
}

export function memberChange(req: Extract<IdentityRequest, { action: "add_member" }>, members: Member[], issuer: string): DirectoryChange | null {
  const m = members.find((x) => x.userId === req.userId);
  if (!m) return null;
  return {
    action: "add_member",
    name: req.name,
    access: req.access,
    sub: m.userId,
    ...(issuer ? { iss: issuer } : {}),
    ...(m.email && m.emailVerified ? { email: m.email.toLowerCase() } : {}),
  };
}
