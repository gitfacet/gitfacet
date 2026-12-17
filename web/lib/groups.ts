// Groups of a repository (`.org/groups/<name>.yaml`) as the reader shows them, and the rules a group
// change must follow. Zero server dependencies: imported by the page and by the browser editor. The
// gateway (server/crates/acl, `validate_group`) has the final word on every rule here.
import { resolve, type RepoModel, type Role } from "./acl.ts";
import type { ReaderNode } from "./reader.ts";

export const GROUPS_DIR = ".org/groups";
export const GROUP_RE = /^\.org\/groups\/([^/]+)\.ya?ml$/;
/** Same as the gateway's `is_group_name`. */
export const GROUP_NAME_RE = /^[a-z0-9][a-z0-9-]*$/;
export const MAX_GROUP_NAME = 64;
export const MAX_MEMBERS = 1000;
/** `@all` is built in: everyone in the directory. A legacy `all.yaml` is ignored. */
export const ALL_GROUP = "all";

export type GroupGrant = { dir: string; role: Role };

export type GroupRow = {
  name: string;
  members: string[];
  /** Folders whose rules grant the group, among those the reader may see. */
  grants: GroupGrant[];
  /** Some rule the reader can't see grants it too: deleting it is refused, without saying where. */
  hiddenGrants: boolean;
};

export type Identity = { name: string; service: boolean };

/** Why `name` can't be a group's name, or null. */
export function groupNameError(name: string): string | null {
  if (!name) return "Give the group a name.";
  if (name === ALL_GROUP) return "@all is built in: it always holds everyone in the directory.";
  if (name.length > MAX_GROUP_NAME) return `A group name has at most ${MAX_GROUP_NAME} characters.`;
  if (!GROUP_NAME_RE.test(name)) return "Use lowercase letters, digits and dashes, starting with a letter or a digit.";
  return null;
}

/** Grants of `@name` in every rule file of the model. */
export function grantsOf(model: RepoModel, name: string): GroupGrant[] {
  const principal = `@${name}`;
  return Object.values(model.perms)
    .flatMap((p) => p.folder.grants.filter((g) => g.principal === principal).map((g) => ({ dir: p.dir, role: g.role })))
    .sort((a, b) => a.dir.localeCompare(b.dir));
}

/**
 * Whose grants `user` may learn: those of a folder whose `.permissions` they can read, the rule of
 * the Permissions menu (folder-access.ts). Seeing a folder is not enough: one shown only on the way
 * to a folder shared inside it ("traverse") keeps its rules to itself.
 */
export const readsRules = (model: RepoModel, user: string) => (dir: string) =>
  !!user && resolve(model, user, dir ? `${dir}/.permissions` : ".permissions", "file").role !== "none";

/**
 * The groups of a model, `@all` first, with only the grants `visible` says the reader may learn
 * (see `readsRules`): a hidden folder gets the same answer as a missing one.
 */
export function groupRows(model: RepoModel, visible: (dir: string) => boolean): GroupRow[] {
  const row = (name: string, members: string[]): GroupRow => {
    const all = grantsOf(model, name);
    const grants = all.filter((g) => visible(g.dir));
    return { name, members, grants, hiddenGrants: grants.length < all.length };
  };
  const everyone = (model.org.directory ?? []).map((e) => e.name);
  const named = Object.entries(model.org.groups)
    .filter(([name]) => name !== ALL_GROUP)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, members]) => row(name, members));
  return [row(ALL_GROUP, everyone), ...named];
}

/** The identities a group may hold: everyone in the directory. */
export const identitiesOf = (model: RepoModel): Identity[] =>
  (model.org.directory ?? []).map((e) => ({ name: e.name, service: e.type === "service" })).sort((a, b) => a.name.localeCompare(b.name));

export type GroupRequest =
  | { action: "create"; name: string; members: string[] }
  | { action: "update"; name: string; members: string[] }
  | { action: "delete"; name: string };

/**
 * The reader's tree with `.org/groups` in it, empty when the repository has no group yet, so a
 * repository admin can open the group editor and create the first one. Only added under a `.org`
 * the person already sees: it reveals nothing they couldn't read.
 */
export function withGroupsFolder(tree: ReaderNode): ReaderNode {
  const org = tree.children?.find((c) => c.path === ".org" && c.type === "dir");
  if (!org || org.children?.some((c) => c.path === GROUPS_DIR)) return tree;
  const groups: ReaderNode = { path: GROUPS_DIR, name: "groups", type: "dir", children: [] };
  const children = [groups, ...(org.children ?? [])].sort((a, b) =>
    a.type !== b.type ? (a.type === "dir" ? -1 : 1) : a.name.localeCompare(b.name, undefined, { sensitivity: "base", numeric: true }),
  );
  return { ...tree, children: tree.children!.map((c) => (c === org ? { ...org, children } : c)) };
}
