import "server-only";
import type { Role } from "@/lib/team";
import { query } from "./db";
import { appRole, isOwner } from "./session";

export type UserWorkspace = {
  /** Organization id (`org_…`). */
  id: string;
  /** `null` until the app has recorded the workspace. */
  slug: string | null;
  name: string;
  role: Role;
  owner: boolean;
};

const SELECT = `SELECT o.id, w.slug, o.name, m.role
   FROM "member" m
   JOIN "organization" o ON o.id = m."organizationId"
   LEFT JOIN workspaces w ON w.org_id = o.id
  WHERE m."userId" = $1`;

type Row = { id: string; slug: string | null; name: string; role: string };

const toWorkspace = (r: Row): UserWorkspace => ({ id: r.id, slug: r.slug, name: r.name, role: appRole(r.role) ?? "org:member", owner: isOwner(r.role) });

/** The workspaces a person belongs to now, oldest membership first. */
export async function listUserWorkspaces(userId: string): Promise<UserWorkspace[]> {
  const { rows } = await query<Row>(`${SELECT} ORDER BY m."createdAt", o.id`, [userId]);
  return rows.map(toWorkspace);
}

/** One of them, or `null`: the answer is the same for a workspace that does not exist. */
export async function userWorkspace(userId: string, by: { slug: string } | { id: string }): Promise<UserWorkspace | null> {
  const [column, value] = "slug" in by ? ["w.slug", by.slug.toLowerCase()] : ["o.id", by.id];
  const { rows } = await query<Row>(`${SELECT} AND ${column} = $2`, [userId, value]);
  return rows[0] ? toWorkspace(rows[0]) : null;
}
