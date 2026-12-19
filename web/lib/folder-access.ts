// What the reader's Permissions menu shows about a page: who has access to its folder, for the
// signed-in person. Runs on the server, so only what that person may know reaches the browser.
import { parentDir, RANK, resolve, type EntryType, type RepoModel, type Role, type RoleOrNone } from "./acl.ts";
import { blockedReason, type DesiredGrant } from "./permissions-edit.ts";

export type InheritedGrant = { principal: string; role: Role; from: string };

export type FolderAccess = {
  /** Folder whose access applies to the page: a file takes the access of its folder. */
  dir: string;
  /** The person's own role on it. */
  role: RoleOrNone;
} & (
  | { kind: "view" }
  /** Full access, but this file can't be changed from the web app. */
  | { kind: "blocked"; reason: string }
  | {
      kind: "edit";
      /** The folder's `.permissions` as it was read: saving is refused if it changed since. */
      baseText: string | null;
      inherit: boolean;
      grants: DesiredGrant[];
      /** Access that comes from the parent folders while `inherit` is on. */
      inherited: InheritedGrant[];
      /** Some parent folders give access through a file this person can't read. */
      hiddenParents: boolean;
      groups: string[];
      people: string[];
      services: string[];
    }
);

/**
 * Only someone with Full access on the folder learns who else has access, like the preview of a
 * change (lib/permissions-save.ts). Each parent `.permissions` is another file: its grants are listed
 * only if the person can read it. `me` is "" for someone who isn't in the directory.
 */
export function folderAccess(model: RepoModel, me: string, path: string, type: EntryType, facetRoles?: Record<string, string>, hiddenParentDirs?: string[]): FolderAccess {
  const dir = type === "dir" ? path : parentDir(path);
  const role = me ? (facetRoles?.[dir] as RoleOrNone | undefined) ?? resolve(model, me, dir, "dir").role : "none";
  if (role !== "admin" || dir === ".org" || dir.startsWith(".org/")) return { kind: "view", dir, role };

  const own = model.perms[dir];
  const reason = blockedReason(own?.text);
  if (reason) return { kind: "blocked", dir, role, reason };

  const inherited = new Map<string, InheritedGrant>();
  let hiddenParents = hiddenParentDirs?.includes(dir) ?? false;
  for (let d = dir; d !== ""; ) {
    d = parentDir(d);
    const perm = model.perms[d];
    if (!perm) continue;
    if (resolve(model, me, perm.path, "file").role === "none") {
      if (perm.folder.grants.length > 0) hiddenParents = true;
    } else
      for (const g of perm.folder.grants) {
        const known = inherited.get(g.principal);
        if (!known || RANK[g.role] > RANK[known.role]) inherited.set(g.principal, { principal: g.principal, role: g.role, from: d });
      }
    if (!perm.folder.inherit) break; // nothing above applies
  }

  const directory = model.org.directory ?? [];
  const names = (service: boolean) =>
    directory
      .filter((e) => (e.type === "service") === service)
      .map((e) => e.name)
      .sort();
  return {
    kind: "edit",
    dir,
    role,
    baseText: own?.text ?? null,
    inherit: own?.folder.inherit ?? true,
    grants: (own?.folder.grants ?? []).map((g) => ({ principal: g.principal, role: g.role })),
    inherited: [...inherited.values()].sort((a, b) => RANK[b.role] - RANK[a.role] || a.principal.localeCompare(b.principal)),
    hiddenParents,
    groups: ["@all", ...Object.keys(model.org.groups).filter((g) => g !== "all").sort().map((g) => `@${g}`)],
    people: names(false),
    services: names(true),
  };
}
