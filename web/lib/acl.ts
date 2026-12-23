// git-acl permission resolution (.permissions v2 format), zero dependencies:
// importable on both server and client. Follows openspec/specs/format-permissions
// and openspec/specs/resolution-droits.

export type Role = "read" | "write" | "admin";
export type RoleOrNone = Role | "none";
export type PushMode = "direct" | "pr";
export type HistoryOnGrant = "none" | "full";

export const RANK: Record<RoleOrNone, number> = { none: 0, read: 1, write: 2, admin: 3 };

export interface GrantRule {
  principal: string; // "alice" or "@group"
  role: Role;
  line: number; // line in the .permissions file (1-based)
}

export interface Scope {
  inherit: boolean;
  inheritLine?: number;
  pushMode?: PushMode;
  historyOnGrant?: HistoryOnGrant;
  grants: GrantRule[];
  /** Write-only CI secret declarations. Values never appear in the model. */
  secrets_ci?: string[];
  line?: number; // line of the files["..."] key for a file scope
}

/** Symbolic links in the repository (ADR-029): refused, or allowed when they stay inside the
 * reader's facet. Set in the root `.permissions` only; `forbid` when it is left out. */
export type SymlinkPolicy = "forbid" | "intra-facet";

export interface PermFile {
  dir: string; // "" for root
  path: string; // path to the .permissions file
  version: number;
  folder: Scope;
  files: Record<string, Scope>;
  symlinks?: SymlinkPolicy; // root only, absent when not written
  errors: string[];
  text?: string; // raw YAML source
}

export interface Org {
  /** Repository admins: the people granted `admin` in the root `.permissions` (see `rootAdmins`). */
  admins: string[];
  groups: Record<string, string[]>; // name (without @) -> members
  directory?: DirectoryEntry[]; // directory entries, to recognize the signed-in person
  /** `.org/identities.yaml`, the legacy `.org/users.yaml`, or `null` without a directory. */
  directoryPath?: string | null;
}

export interface DirectoryEntry {
  name: string;
  /** Person (default) or service account (`agent-…`, machine id `mch_…`). */
  type?: "user" | "service";
  iss?: string;
  sub?: string;
  email?: string;
  owner?: string;
}

/** True for a service account of the directory. */
export const isService = (org: Org, name: string) => (org.directory ?? []).some((e) => e.name === name && e.type === "service");

/**
 * Repository admins, with the gateway's rule (server/crates/acl): the people granted `admin` in the
 * root `.permissions`, by name, through a group, or through `@all` (everyone in the directory).
 * Never a service account. They alone change `.org/`; they get no right the rules don't give them.
 */
export function rootAdmins(root: PermFile | undefined, groups: Record<string, string[]>, directory: DirectoryEntry[]): string[] {
  const out = new Set<string>();
  for (const g of root?.folder.grants ?? []) {
    if (g.role !== "admin") continue;
    if (g.principal === "@all") directory.forEach((e) => out.add(e.name));
    else if (g.principal.startsWith("@")) (groups[g.principal.slice(1)] ?? []).forEach((m) => out.add(m));
    else out.add(g.principal);
  }
  const services = new Set(directory.filter((e) => e.type === "service").map((e) => e.name));
  return [...out].filter((n) => !services.has(n)).sort();
}

/**
 * Name of the signed-in person in the directory, with the gateway's rule: the entry bound to
 * their `sub`, else an entry without `sub` whose email is one of their verified emails. Service
 * accounts never match a person.
 */
function normalizeIssuer(issuer: string | undefined): string | undefined {
  const normalized = issuer?.trim().replace(/\/+$/, "");
  return normalized || undefined;
}

/**
 * An entry with an issuer is bound to that issuer, while legacy entries without one remain
 * compatible with every issuer (the same `issuer_matches` rule as the gateway ACL).
 */
function issuerMatches(entry: DirectoryEntry, issuer: string | undefined): boolean {
  const wanted = normalizeIssuer(entry.iss);
  if (!wanted) return true;
  const actual = normalizeIssuer(issuer);
  return !!actual && actual === wanted;
}

export function directoryName(org: Org, sub: string, verifiedEmails: string[], issuer?: string, machine = false): string | null {
  // Machine credentials must never bind a human, including by pending email.
  if (machine || sub.startsWith("mch_")) return null;
  const dir = (org.directory ?? []).filter((e) => e.type !== "service");
  const bySub = dir.find((e) => e.sub === sub && issuerMatches(e, issuer));
  if (bySub) return bySub.name;
  const emails = new Set(verifiedEmails.map((e) => e.toLowerCase()));
  return dir.find((e) => !e.sub && e.email && emails.has(e.email.toLowerCase()) && issuerMatches(e, issuer))?.name ?? null;
}

export type EntryType = "file" | "dir";
export interface Entry {
  path: string; // "" = root
  type: EntryType;
  size?: number;
  sha?: string;
}

export interface RepoModel {
  entries: Entry[];
  perms: Record<string, PermFile>; // key = directory
  org: Org;
}

export interface Step {
  kind: "reset" | "grant";
  source: string; // path to .permissions
  line?: number;
  text: string;
}

export interface Resolution {
  role: RoleOrNone;
  steps: Step[];
  pushMode: PushMode;
  historyOnGrant: HistoryOnGrant;
}

export const maxRole = (a: RoleOrNone, b: RoleOrNone): RoleOrNone => (RANK[a] >= RANK[b] ? a : b);

export const parentDir = (path: string) => (path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");
export const baseName = (path: string) => path.slice(path.lastIndexOf("/") + 1);

/** Directories to walk from the root down to the folder holding rules for `path`. */
export function dirChain(path: string, type: EntryType): string[] {
  const target = type === "dir" ? path : parentDir(path);
  const chain = [""];
  if (!target) return chain;
  const parts = target.split("/");
  for (let i = 1; i <= parts.length; i++) chain.push(parts.slice(0, i).join("/"));
  return chain;
}

function matches(rule: GrantRule, user: string, org: Org) {
  // @all is a built-in group in the Rust ACL engine. It covers every identity
  // declared in the directory, including service accounts. An empty user is
  // the sentinel used for an identity absent from the directory.
  if (rule.principal === "@all") return user.length > 0;

  if (rule.principal.startsWith("@")) return org.groups[rule.principal.slice(1)]?.includes(user) ?? false;
  return rule.principal === user;
}

function applyScope(
  scope: Scope,
  label: string,
  source: string,
  user: string,
  org: Org,
  acc: { role: RoleOrNone; steps: Step[] },
) {
  if (!scope.inherit) {
    acc.role = "none";
    acc.steps.push({ kind: "reset", source, line: scope.inheritLine, text: `${label}: inherit: false → inherited rights reset` });
  }
  for (const rule of scope.grants) {
    if (!matches(rule, user, org)) continue;
    acc.role = maxRole(acc.role, rule.role);
    const via = rule.principal.startsWith("@") ? ` (${user} ∈ ${rule.principal})` : "";
    acc.steps.push({ kind: "grant", source, line: rule.line, text: `${label}: "${rule.principal}": ${rule.role}${via}` });
  }
}

/** Effective role of `user` on `path`, with a trace of each rule applied (equivalent to `explain`). */
export function resolve(repo: RepoModel, user: string, path: string, type: EntryType): Resolution {
  const acc: { role: RoleOrNone; steps: Step[] } = { role: "none", steps: [] };
  let pushMode: PushMode = "direct";
  let historyOnGrant: HistoryOnGrant = "none";

  for (const dir of dirChain(path, type)) {
    const p = repo.perms[dir];
    if (!p) continue;
    applyScope(p.folder, `/${dir}`, p.path, user, repo.org, acc);
    if (p.folder.pushMode) pushMode = p.folder.pushMode;
    if (p.folder.historyOnGrant) historyOnGrant = p.folder.historyOnGrant;
  }

  if (type === "file") {
    const p = repo.perms[parentDir(path)];
    const entry = p?.files[baseName(path)];
    if (p && entry) {
      applyScope(entry, `files["${baseName(path)}"]`, p.path, user, repo.org, acc);
      if (entry.pushMode) pushMode = entry.pushMode;
      if (entry.historyOnGrant) historyOnGrant = entry.historyOnGrant;
    }
  }

  const dirPath = repo.org.directoryPath ?? ".org/identities.yaml";
  // A service account reads and writes at most: admin would let it change its own rights.
  if (acc.role === "admin" && isService(repo.org, user)) {
    acc.steps.push({ kind: "reset", source: dirPath, text: `${user} is a service account: capped at write` });
    acc.role = "write";
  }
  return { role: acc.role, steps: acc.steps, pushMode, historyOnGrant };
}

/** Whether `@all` is granted anything anywhere: a person newly listed in the directory, with no rule of their own, sees something. */
export function allSeesSomething(repo: RepoModel): boolean {
  return Object.values(repo.perms).some((p) => [p.folder, ...Object.values(p.files)].some((s) => s.grants.some((g) => g.principal === "@all")));
}

/** All known users: group members, repository admins, and principals named in grants. */
export function knownUsers(repo: RepoModel): string[] {
  const users = new Set<string>(repo.org.admins);
  for (const members of Object.values(repo.org.groups)) members.forEach((m) => users.add(m));
  for (const p of Object.values(repo.perms)) {
    for (const scope of [p.folder, ...Object.values(p.files)]) {
      for (const g of scope.grants) if (!g.principal.startsWith("@")) users.add(g.principal);
    }
  }
  return [...users].sort();
}

export type Visibility = "full" | "traverse" | "hidden";

/**
 * A user's view: a path is visible if they have at least `read`.
 * A folder with no rights that contains a visible path is shown as "traverse"
 * (e.g. a single shared file, like a Notion page shared outside its workspace).
 */
export function visibilityMap(repo: RepoModel, user: string): Map<string, { role: RoleOrNone; vis: Visibility }> {
  const out = new Map<string, { role: RoleOrNone; vis: Visibility }>();
  for (const e of repo.entries) {
    const role = resolve(repo, user, e.path, e.type).role;
    out.set(e.path, { role, vis: role === "none" ? "hidden" : "full" });
  }
  for (const e of repo.entries) {
    if (out.get(e.path)!.vis !== "full") continue;
    let d = e.path ? parentDir(e.path) : null;
    while (d !== null) {
      const cur = out.get(d);
      if (cur && cur.vis === "hidden") cur.vis = "traverse";
      d = d ? parentDir(d) : null;
    }
  }
  return out;
}
