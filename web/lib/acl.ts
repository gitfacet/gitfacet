// Résolution des permissions git-acl (format .permissions v2), sans dépendance :
// importable côté serveur comme côté client. Suit la spécification openspec/specs/format-permissions
// et openspec/specs/resolution-droits.

export type Role = "read" | "write" | "admin";
export type RoleOrNone = Role | "none";
export type PushMode = "direct" | "pr";
export type HistoryOnGrant = "none" | "full";

export const RANK: Record<RoleOrNone, number> = { none: 0, read: 1, write: 2, admin: 3 };

export interface GrantRule {
  principal: string; // "alice" ou "@groupe"
  role: Role;
  line: number; // ligne dans le fichier .permissions (1-based)
}

export interface Scope {
  inherit: boolean;
  inheritLine?: number;
  pushMode?: PushMode;
  historyOnGrant?: HistoryOnGrant;
  grants: GrantRule[];
  line?: number; // ligne de la clé files["…"] pour une portée fichier
}

export interface PermFile {
  dir: string; // "" pour la racine
  path: string; // chemin du fichier .permissions
  version: number;
  folder: Scope;
  files: Record<string, Scope>;
  errors: string[];
  text?: string; // raw YAML source, shown as-is in the explorer
}

export interface Org {
  admins: string[];
  groups: Record<string, string[]>; // nom (sans @) → membres
  directory?: DirectoryEntry[]; // .org/users.yaml entries, to recognize the signed-in person
}

export interface DirectoryEntry {
  name: string;
  sub?: string;
  email?: string;
}

/**
 * Name of the signed-in person in `.org/users.yaml`, with the gateway's rule: the entry bound to
 * their `sub`, else an entry without `sub` whose email is one of their verified emails.
 */
export function directoryName(org: Org, sub: string, verifiedEmails: string[]): string | null {
  const dir = org.directory ?? [];
  const bySub = dir.find((e) => e.sub === sub);
  if (bySub) return bySub.name;
  const emails = new Set(verifiedEmails.map((e) => e.toLowerCase()));
  return dir.find((e) => !e.sub && e.email && emails.has(e.email.toLowerCase()))?.name ?? null;
}

export type EntryType = "file" | "dir";
export interface Entry {
  path: string; // "" = racine
  type: EntryType;
}

export interface RepoModel {
  entries: Entry[];
  perms: Record<string, PermFile>; // clé = dossier
  org: Org;
}

export interface Step {
  kind: "superadmin" | "reset" | "grant";
  source: string; // chemin du .permissions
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

/** Dossiers à parcourir de la racine jusqu'au dossier qui porte les règles de `path`. */
export function dirChain(path: string, type: EntryType): string[] {
  const target = type === "dir" ? path : parentDir(path);
  const chain = [""];
  if (!target) return chain;
  const parts = target.split("/");
  for (let i = 1; i <= parts.length; i++) chain.push(parts.slice(0, i).join("/"));
  return chain;
}

function matches(rule: GrantRule, user: string, org: Org) {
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

/** Rôle effectif de `user` sur `path`, avec la trace de chaque règle appliquée (équivalent de `explain`). */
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

  if (repo.org.admins.includes(user)) {
    return {
      role: "admin",
      steps: [{ kind: "superadmin", source: ".org/users.yaml", text: `${user} is a super-admin (admin: true in .org/users.yaml)` }, ...acc.steps],
      pushMode,
      historyOnGrant,
    };
  }
  return { role: acc.role, steps: acc.steps, pushMode, historyOnGrant };
}

/** Tous les utilisateurs connus : membres des groupes, super-admins et principaux nommés dans les grants. */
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
 * Vue d'un utilisateur : un chemin est visible s'il a au moins `read`.
 * Un dossier sans droit mais qui contient un chemin visible est affiché « en transit »
 * (cas du fichier partagé seul, comme une page Notion partagée hors de son espace).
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
