// Changes the reader's Permissions menu makes to a folder's rules before they are committed. Zero
// dependencies: runs in the browser. Access adds up: with `inherit` on, someone's role on the folder is
// the highest of what the parent folders give and what the folder's own rules give. So a grant here
// can only raise access; lowering what a parent gives means detaching the folder from its parents.
import { RANK, type Role } from "./acl.ts";

export type Grant = { principal: string; role: Role };
export type Draft = { inherit: boolean; grants: Grant[] };

const ROLES: Role[] = ["read", "write", "admin"];

/** The highest role a principal may hold: a service account never gets Full access. */
export const capOf = (service: boolean): Role => (service ? "write" : "admin");

/** The role a principal has from the parent folders, while the folder inherits. */
export function inheritedRole(draft: Draft, inherited: Grant[], principal: string): Role | null {
  if (!draft.inherit) return null;
  return inherited.find((g) => g.principal === principal)?.role ?? null;
}

/** The role a new grant starts with: one step above what the parents give, when that can be raised. */
export function startingRole(draft: Draft, inherited: Grant[], principal: string, service: boolean): Role {
  const from = inheritedRole(draft, inherited, principal);
  if (!from) return "read";
  const next = ROLES[Math.min(ROLES.indexOf(from) + 1, ROLES.indexOf(capOf(service)))];
  return next;
}

/** Whether a grant of the folder's own changes nothing, the parents giving as much or more. */
export function hasNoEffect(draft: Draft, inherited: Grant[], grant: Grant): boolean {
  const from = inheritedRole(draft, inherited, grant.principal);
  return !!from && RANK[from] >= RANK[grant.role];
}

/** Sets (or, with `null`, removes) a principal's grant of the folder's own. */
export function setGrant(draft: Draft, principal: string, role: Role | null): Draft {
  const rest = draft.grants.filter((g) => g.principal !== principal);
  if (role === null) return { ...draft, grants: rest };
  const at = draft.grants.findIndex((g) => g.principal === principal);
  if (at < 0) return { ...draft, grants: [...draft.grants, { principal, role }] };
  return { ...draft, grants: draft.grants.map((g, i) => (i === at ? { principal, role } : g)) };
}

/**
 * What choosing `role` (or Remove) on a row inherited from the parents does: raising it adds a grant
 * on the folder; lowering or removing it can only be done once detached (`restricts`).
 */
export function changeInherited(draft: Draft, inherited: Grant[], principal: string, role: Role | null): { restricts: boolean; next: Draft } {
  const from = inheritedRole(draft, inherited, principal);
  if (from && role && RANK[role] > RANK[from]) return { restricts: false, next: setGrant(draft, principal, role) };
  if (from && role === from) return { restricts: false, next: draft };
  return { restricts: true, next: setGrant(detach(draft, inherited), principal, role) };
}

/**
 * Stops inheriting, keeping everyone's access: what the parents gave is copied onto the folder, each
 * principal at the highest of their inherited and own roles. Order: inherited first, then the rest.
 */
export function detach(draft: Draft, inherited: Grant[]): Draft {
  if (!draft.inherit) return draft;
  const out = new Map<string, Role>();
  for (const g of [...inherited, ...draft.grants]) {
    const known = out.get(g.principal);
    if (!known || RANK[g.role] > RANK[known]) out.set(g.principal, g.role);
  }
  return { inherit: false, grants: [...out].map(([principal, role]) => ({ principal, role })) };
}
