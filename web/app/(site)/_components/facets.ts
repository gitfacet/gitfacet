/*
 * "1 repository → N facets" example, ported from site/src/data/facets.ts.
 *
 * Roles are resolved with the algorithm from the permissions spec: walk from the root down to the
 * folder, `inherit: false` resets the role, then keep the strongest role among the `grants` that
 * name the identity.
 */

export type Role = "read" | "write" | "admin";
export type IdentityId = "leadership" | "finance" | "product" | "bot";

interface PermissionsFile {
  /** Folder holding the file ("" = repository root). */
  dir: string;
  inherit?: boolean;
  grants: Record<string, Role>;
}

const permissionsFiles: PermissionsFile[] = [
  { dir: "", grants: { "@leadership": "admin" } },
  { dir: "finance", grants: { "@finance": "write", "accounting-bot": "read" } },
  { dir: "finance/salaries", inherit: false, grants: { "@leadership": "admin" } },
  { dir: "product", grants: { "@product": "write", "@finance": "read" } },
];

export interface Identity {
  id: IdentityId;
  /** Principal as written in `grants`. */
  principal: string;
  kind: "human" | "AI agent";
}

export const identities: Identity[] = [
  { id: "leadership", principal: "@leadership", kind: "human" },
  { id: "finance", principal: "@finance", kind: "human" },
  { id: "product", principal: "@product", kind: "human" },
  { id: "bot", principal: "accounting-bot", kind: "AI agent" },
];

const RANK: Record<Role, number> = { read: 1, write: 2, admin: 3 };

function resolveRole(principal: string, dir: string): Role | null {
  const parts = dir === "" ? [] : dir.split("/");
  let role: Role | null = null;
  for (let depth = 0; depth <= parts.length; depth += 1) {
    const file = permissionsFiles.find((f) => f.dir === parts.slice(0, depth).join("/"));
    if (!file) continue;
    if (file.inherit === false) role = null;
    const granted = file.grants[principal];
    if (granted && (role === null || RANK[granted] > RANK[role])) role = granted;
  }
  return role;
}

/** `.org/` (groups and repository admins) is readable by whoever reads the repository root. */
const ORG = ".org";

export interface TreeRow {
  name: string;
  depth: number;
  kind: "dir" | "file";
  /** Folder that decides whether the row is visible. */
  scope: string;
  note?: string;
}

export const tree: TreeRow[] = [
  { name: ".org/", depth: 0, kind: "dir", scope: ORG, note: "groups and repository admins" },
  { name: ".permissions", depth: 0, kind: "file", scope: "" },
  { name: "leadership/", depth: 0, kind: "dir", scope: "leadership" },
  { name: "strategy-2027.md", depth: 1, kind: "file", scope: "leadership" },
  { name: "finance/", depth: 0, kind: "dir", scope: "finance" },
  { name: ".permissions", depth: 1, kind: "file", scope: "finance" },
  { name: "q3-budget.md", depth: 1, kind: "file", scope: "finance" },
  { name: "salaries/", depth: 1, kind: "dir", scope: "finance/salaries" },
  { name: ".permissions", depth: 2, kind: "file", scope: "finance/salaries" },
  { name: "pay-grid-2027.md", depth: 2, kind: "file", scope: "finance/salaries" },
  { name: "product/", depth: 0, kind: "dir", scope: "product" },
  { name: ".permissions", depth: 1, kind: "file", scope: "product" },
  { name: "roadmap.md", depth: 1, kind: "file", scope: "product" },
];

export function roleOn(identity: Identity, scope: string): Role | null {
  if (scope === ORG) return resolveRole(identity.principal, "") ? "read" : null;
  return resolveRole(identity.principal, scope);
}

export const folders: { scope: string; label: string }[] = [
  { scope: ORG, label: ".org/" },
  { scope: "leadership", label: "leadership/" },
  { scope: "finance", label: "finance/" },
  { scope: "finance/salaries", label: "finance/salaries/" },
  { scope: "product", label: "product/" },
];

export interface Commit {
  message: string;
  scopes: string[];
}

/** Newest first, like `git log`. */
export const commits: Commit[] = [
  { message: "2027 pricing: list prices and target margin", scopes: ["product", "finance"] },
  { message: "November month-end close", scopes: ["finance"] },
  { message: "Strategy committee minutes", scopes: ["leadership"] },
  { message: "2027 pay grid", scopes: ["finance/salaries"] },
  { message: "Revised Q3 budget", scopes: ["finance"] },
  { message: "2027 roadmap", scopes: ["product"] },
  { message: "Add a second repository admin", scopes: [ORG] },
  { message: "Set up groups and permissions", scopes: [ORG, "", "finance", "finance/salaries", "product"] },
];

export const scopeLabel = (scope: string): string => (scope === "" ? "/" : scope === ORG ? ".org/" : `${scope}/`);

export function commitVisibleTo(commit: Commit, identity: Identity): boolean {
  return commit.scopes.some((scope) => roleOn(identity, scope) !== null);
}

/** Fake but stable short commit id. Each facet has its own, since its history is rewritten. */
function shortHash(seed: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < seed.length; i += 1) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0").slice(0, 7);
}

export const upstreamHash = (index: number): string => shortHash(`upstream:${commits.length - index}`);
export const facetHash = (identity: Identity, index: number): string =>
  shortHash(`${identity.id}:${commits.length - index}`);
