// The people of a workspace next to what each repository knows about them: the workspace's members and
// invitations merged with each repository's directory (`.org/identities.yaml`). Pure. Matching follows
// the gateway (server/crates/acl/src/directory.rs), so the page never shows access it would refuse.
import { MAX_NAME, NAME_RE, SERVICE_PREFIX, type Identity, type DirectoryChange, type IdentityRequest } from "./identities.ts";
import type { Invitation, Member } from "./team.ts";

/**
 * How a directory entry relates to the workspace:
 * - `linked`: bound to this member's account;
 * - `email`: recognizes this member by their verified email;
 * - `waiting`: names an email nobody in the workspace has verified yet;
 * - `other_issuer`: bound to an account of another sign-in service;
 * - `outside`: bound to an account that isn't a member here;
 * - `incomplete`: has neither an account nor an email, so it matches nobody.
 */
export type LinkState = "linked" | "email" | "waiting" | "other_issuer" | "outside" | "incomplete";

export type RepoPerson = { name: string; admin: boolean; email?: string; state: LinkState };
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
 * One row per person across the repositories: members, then invitations, then directory entries that
 * match neither. Those are the same person when they are bound to the same account or, unbound, name
 * the same email; never because two repositories use the same name.
 */
export function mergePeople(team: { members: Member[]; invitations: Invitation[] }, repos: RepoDirectory[], issuer: string): PersonRow[] {
  const rows: PersonRow[] = [
    ...team.members.map((m): PersonRow => ({ key: m.userId, member: m, invitation: null, identities: {} })),
    ...team.invitations.map((inv): PersonRow => ({ key: inv.id, member: null, invitation: inv, identities: {} })),
  ];
  const others = new Map<string, PersonRow>();
  for (const repo of repos) {
    const left = new Map(repo.identities.filter((i) => i.type === "user").map((i) => [i.name, i]));
    const take = (row: PersonRow, i: Identity | null | undefined, state: LinkState) => {
      if (!i || !left.delete(i.name)) return;
      row.identities[repo.id] = { name: i.name, admin: i.admin, email: i.email, state };
    };
    for (const row of rows) {
      if (row.member) {
        const i = identityOf(row.member, [...left.values()], issuer);
        take(row, i, i?.sub ? "linked" : "email");
      } else {
        const email = row.invitation!.email.toLowerCase();
        take(row, [...left.values()].find((x) => !x.sub && issuerMatches(x, issuer) && x.email === email), "waiting");
      }
    }
    for (const i of [...left.values()]) {
      const own = `identity:${repo.id}:${i.name}`;
      let key = i.sub ? `account:${trim(i.iss ?? "")}|${i.sub}` : i.email ? `email:${trim(i.iss ?? "")}|${i.email}` : own;
      if (others.get(key)?.identities[repo.id]) key = own; // listed twice in one repository
      const row = others.get(key) ?? { key, member: null, invitation: null, identities: {} };
      others.set(key, row);
      take(row, i, !issuerMatches(i, issuer) ? "other_issuer" : i.sub ? "outside" : i.email ? "waiting" : "incomplete");
    }
  }
  return [...rows, ...others.values()];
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
export function memberChange(req: Extract<IdentityRequest, { action: "add_member" }>, members: Member[], issuer: string): DirectoryChange | null {
  const m = members.find((x) => x.userId === req.userId);
  if (!m) return null;
  return {
    action: "add_member",
    name: req.name,
    admin: req.admin,
    sub: m.userId,
    ...(issuer ? { iss: issuer } : {}),
    ...(m.email && m.emailVerified ? { email: m.email.toLowerCase() } : {}),
  };
}
