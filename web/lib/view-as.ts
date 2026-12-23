// "View as": a workspace admin reads a repository the way someone else would see it. It only ever
// narrows the admin's own view: a path is shown when both of them can read it (SEC-29). Zero server
// dependencies: the cookie helpers are shared with the browser.
import { dirChain, resolve, type Entry, type EntryType, type RepoModel, type Role } from "./acl.ts";
import { treeFromEntries, type ReaderCoreContext } from "./reader.ts";

export type OkContext<Source = unknown> = Extract<ReaderCoreContext<Source>, { kind: "ok" }>;

/** Who the admin can view a repository as, and who they are viewing it as now. */
export type ViewAs = {
  repoId: string;
  /** The admin's own name in the repository's directory. */
  me: string;
  people: string[];
  services: string[];
  /** The person being viewed as, or `null` for the admin's own view. */
  current: string | null;
};

/**
 * Session cookie holding the current choice, as `<repository id>:<name>`. A cookie and not a query
 * parameter because the reader's layout (the sidebar tree) needs it too. It grants nothing: the
 * server checks the admin and the name again on every request.
 */
export const VIEW_AS_COOKIE = "gitfacet_view_as";

/** `document.cookie` string choosing `name` in a repository, or going back to one's own view with `null`. */
export function viewAsCookie(repoId: string, name: string | null): string {
  const value = name === null ? "" : encodeURIComponent(`${repoId}:${name}`);
  return `${VIEW_AS_COOKIE}=${value}; Path=/; SameSite=Lax${name === null ? "; Max-Age=0" : ""}`;
}

/** The name a (decoded) cookie value chooses in this repository, or `null`. */
export function viewAsChoice(cookie: string | undefined, repoId: string): string | null {
  const prefix = `${repoId}:`;
  return cookie?.startsWith(prefix) ? cookie.slice(prefix.length) || null : null;
}

/**
 * The view-as state for the signed-in person, or `null` when they can't use it. It takes a workspace
 * admin who is also an admin of this repository: anyone else may be missing the rules and groups
 * needed to work out someone's rights. `policy` is their context on the default branch, whose
 * `.permissions` govern every branch.
 */
export function viewAsState(policy: OkContext, workspaceAdmin: boolean, cookie: string | undefined): ViewAs | null {
  const { me, model, record } = policy;
  if (!workspaceAdmin || !me || !policy.isRepoAdmin) return null;
  const files = new Set(model.entries.map((e) => e.path));
  const readable = (group: string) => files.has(`.org/groups/${group}.yaml`) || files.has(`.org/groups/${group}.yml`);
  if (!Object.keys(model.org.groups).every((g) => g === "all" || readable(g))) return null;

  const names = (service: boolean) =>
    (model.org.directory ?? [])
      .filter((e) => e.name !== me && (e.type === "service") === service)
      .map((e) => e.name)
      .sort();
  const people = names(false);
  const services = names(true);
  const choice = viewAsChoice(cookie, record.id);
  const current = choice && (people.includes(choice) || services.includes(choice)) ? choice : null;
  return { repoId: record.id, me, people, services, current };
}

/**
 * `ctx` as `user` would see it, within what the caller sees. `ctx` holds only the caller's own
 * entries (the gateway filters them) and keeps the caller's `source`, so file contents are still
 * read with the caller's rights.
 */
export function contextAs<Source>(ctx: OkContext<Source>, policy: OkContext, user: string): OkContext<Source> {
  const { perms, org } = policy.model;
  const callerRole = (path: string, type: EntryType) =>
    ctx.facetRoles ? (ctx.facetRoles[path] ?? "none") : resolve(policy.model, ctx.me ?? "", path, type).role;

  // A folder the caller only passes through may hold rules they can't read. Below it `user`'s rights
  // are unknown, until a readable `inherit: false` starts over: leave those paths out.
  const known = (e: Entry) =>
    dirChain(e.path, e.type).reduce((ok, dir) => callerRole(dir, "dir") !== "none" && (ok || perms[dir]?.folder.inherit === false), true);

  const candidates = ctx.model.entries.filter((e) => e.type === "dir" || callerRole(e.path, "file") !== "none");
  const rules: RepoModel = { entries: candidates, perms, org };
  const facetRoles: Record<string, string> = Object.fromEntries(ctx.model.entries.map((e) => [e.path, "none"]));
  for (const e of [{ path: "", type: "dir" } as Entry, ...candidates]) if (known(e)) facetRoles[e.path] = resolve(rules, user, e.path, e.type).role;

  // Folders on the way to a readable path stay, as in a clone.
  const shown = new Set(
    candidates.filter((e) => facetRoles[e.path] !== "none").flatMap((e) => e.path.split("/").map((_, i, parts) => parts.slice(0, i + 1).join("/"))),
  );
  const entries = candidates.filter((e) => shown.has(e.path));
  return { ...ctx, me: user, model: { entries, perms, org }, facetRoles, isRepoAdmin: false, tree: treeFromEntries(entries) };
}

/**
 * What the person `ctx` stands for can do in each folder it shows, by path. A folder they only pass through,
 * to reach something deeper, has no entry. Only from resolved rights: working them out from the rules the
 * person can read would miss the ones they can't.
 */
export function folderRoles(ctx: OkContext): Record<string, Role> {
  const out: Record<string, Role> = {};
  for (const e of ctx.model.entries) {
    if (e.type !== "dir" || !e.path) continue;
    const role = ctx.facetRoles?.[e.path];
    if (role === "read" || role === "write" || role === "admin") out[e.path] = role;
  }
  return out;
}
