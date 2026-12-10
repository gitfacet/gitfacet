/*
 * "1 repo -> N facets" sample dataset: single source of truth for the rendered .permissions
 * files, the facet viewer, the hero prism, and the terminal snippet.
 *
 * Roles are computed here using the specification's algorithm (permission resolution):
 * walk from root down to the folder, `inherit: false` resets the role to none, then keep the
 * highest role among the `grants` matching the identity.
 * File format follows ADR-001: folder granularity, keys `version`, `inherit`, `grants`.
 */

export type Role = 'read' | 'write' | 'admin';
export type IdentityId = 'leadership' | 'finance' | 'product' | 'bot';

export interface PermissionsFile {
  /** Folder holding the file ('' = repository root). */
  dir: string;
  version: 2;
  inherit?: boolean;
  grants: Record<string, Role>;
  /** Explanatory sentence displayed below the file. */
  caption: string;
}

export const permissionsFiles: PermissionsFile[] = [
  {
    dir: '',
    version: 2,
    grants: { '@leadership': 'admin' },
    caption: 'At the root: leadership administers the entire repository. Nobody else has access by default.',
  },
  {
    dir: 'finance',
    version: 2,
    grants: { '@finance': 'write', 'accounting-bot': 'read' },
    caption: 'The finance team writes, the accounting bot reads. Leadership keeps admin inherited from the root.',
  },
  {
    dir: 'finance/salaries',
    version: 2,
    inherit: false,
    grants: { '@leadership': 'admin' },
    caption: 'inherit: false breaks inheritance: only leadership can enter. For everyone else, this folder does not exist.',
  },
  {
    dir: 'product',
    version: 2,
    grants: { '@product': 'write', '@finance': 'read' },
    caption: 'The product team writes, finance reads the roadmap to plan the budget.',
  },
];

/* --- Guardrail: displayed format must stay valid for the server ------------------------- */

const ALLOWED_KEYS = new Set(['dir', 'caption', 'version', 'inherit', 'grants']);
/** Same pattern as docs/permissions.schema.json: @all, @group, or user ID, never "agent-...". */
const PRINCIPAL = /^(@all|@[a-z0-9][a-z0-9-]*|(?!agent-)[a-z0-9][a-z0-9._-]*)$/;
const ROLES: readonly Role[] = ['read', 'write', 'admin'];

for (const file of permissionsFiles) {
  const where = `${file.dir || '(root)'}/.permissions`;
  for (const key of Object.keys(file)) {
    if (!ALLOWED_KEYS.has(key)) throw new Error(`${where}: forbidden key "${key}"`);
  }
  if (file.version !== 2) throw new Error(`${where}: version must be 2`);
  if (file.inherit !== undefined && typeof file.inherit !== 'boolean') {
    throw new Error(`${where}: inherit must be true or false`);
  }
  for (const [principal, role] of Object.entries(file.grants)) {
    if (!PRINCIPAL.test(principal)) throw new Error(`${where}: invalid principal "${principal}"`);
    if (!ROLES.includes(role)) throw new Error(`${where}: unknown role "${role}"`);
  }
}

/* --- Identities --------------------------------------------------------------------------- */

export interface Identity {
  id: IdentityId;
  /** Principal as written in `grants`. */
  principal: string;
  kind: 'human' | 'AI agent';
  who: string;
}

export const identities: Identity[] = [
  { id: 'leadership', principal: '@leadership', kind: 'human', who: 'A member of leadership' },
  { id: 'finance', principal: '@finance', kind: 'human', who: 'A member of the finance team' },
  { id: 'product', principal: '@product', kind: 'human', who: 'A member of the product team' },
  { id: 'bot', principal: 'accounting-bot', kind: 'AI agent', who: 'An accounting AI agent' },
];

/* --- Permission resolution ---------------------------------------------------------------- */

const RANK: Record<Role, number> = { read: 1, write: 2, admin: 3 };

/** Effective role of `principal` on folder `dir` ('' = root), or `null` if none. */
export function resolveRole(principal: string, dir: string): Role | null {
  const parts = dir === '' ? [] : dir.split('/');
  let role: Role | null = null;
  for (let depth = 0; depth <= parts.length; depth += 1) {
    const current = parts.slice(0, depth).join('/');
    const file = permissionsFiles.find((f) => f.dir === current);
    if (!file) continue;
    if (file.inherit === false) role = null;
    const granted = file.grants[principal];
    if (granted && (role === null || RANK[granted] > RANK[role])) role = granted;
  }
  return role;
}

/* --- File tree ---------------------------------------------------------------------------- */

export interface TreeRow {
  /** Display name. */
  name: string;
  /** Indentation depth (0 = repository root). */
  depth: number;
  kind: 'dir' | 'file';
  /** Folder controlling row visibility ('.org' follows its own rule). */
  scope: string;
  note?: string;
}

/**
 * `.org/` (groups and super-admins) is not governed by `grants`: it is readable by anyone who
 * can read the repository root, and only super-admins can modify it.
 */
const ORG = '.org';

export const tree: TreeRow[] = [
  { name: '.org/', depth: 0, kind: 'dir', scope: ORG, note: 'groups and super-admins' },
  { name: '.permissions', depth: 0, kind: 'file', scope: '' },
  { name: 'leadership/', depth: 0, kind: 'dir', scope: 'leadership' },
  { name: 'strategy-2027.md', depth: 1, kind: 'file', scope: 'leadership' },
  { name: 'finance/', depth: 0, kind: 'dir', scope: 'finance' },
  { name: '.permissions', depth: 1, kind: 'file', scope: 'finance' },
  { name: 'q3-budget.md', depth: 1, kind: 'file', scope: 'finance' },
  { name: 'salaries/', depth: 1, kind: 'dir', scope: 'finance/salaries' },
  { name: '.permissions', depth: 2, kind: 'file', scope: 'finance/salaries' },
  { name: 'pay-bands-2027.md', depth: 2, kind: 'file', scope: 'finance/salaries' },
  { name: 'product/', depth: 0, kind: 'dir', scope: 'product' },
  { name: '.permissions', depth: 1, kind: 'file', scope: 'product' },
  { name: 'roadmap.md', depth: 1, kind: 'file', scope: 'product' },
];

/** Effective role of an identity on a scope (folder, root, or `.org`). */
export function roleOn(identity: Identity, scope: string): Role | null {
  if (scope === ORG) return resolveRole(identity.principal, '') ? 'read' : null;
  return resolveRole(identity.principal, scope);
}

/** The five folders in the example, in tree order. */
export const folders: { scope: string; label: string }[] = [
  { scope: ORG, label: '.org/' },
  { scope: 'leadership', label: 'leadership/' },
  { scope: 'finance', label: 'finance/' },
  { scope: 'finance/salaries', label: 'finance/salaries/' },
  { scope: 'product', label: 'product/' },
];

/** Identities that cannot see a given scope (used to hide rows in CSS). */
export function hiddenFor(scope: string): IdentityId[] {
  return identities.filter((identity) => roleOn(identity, scope) === null).map((identity) => identity.id);
}

/* --- Commit log --------------------------------------------------------------------------- */

export interface Commit {
  message: string;
  /** Scopes touched by the commit. */
  scopes: string[];
}

/** Newest to oldest, matching `git log`. */
export const commits: Commit[] = [
  { message: '2027 pricing: list prices and target margin', scopes: ['product', 'finance'] },
  { message: 'November accounting close', scopes: ['finance'] },
  { message: 'Strategy committee minutes', scopes: ['leadership'] },
  { message: '2027 pay bands', scopes: ['finance/salaries'] },
  { message: 'Revised Q3 budget', scopes: ['finance'] },
  { message: '2027 roadmap', scopes: ['product'] },
  { message: 'Add second super-admin', scopes: [ORG] },
  { message: 'Initialize groups and permissions', scopes: [ORG, '', 'finance', 'finance/salaries', 'product'] },
];

export const scopeLabel = (scope: string): string => (scope === '' ? '/' : scope === ORG ? '.org/' : `${scope}/`);

/** A commit appears in a facet if it touches at least one path the identity can read. */
export function commitVisibleTo(commit: Commit, identity: Identity): boolean {
  return commit.scopes.some((scope) => roleOn(identity, scope) !== null);
}

/**
 * Short dummy-but-stable commit hash. Each facet gets its own hashes because its history is
 * rewritten to contain only what the identity is allowed to read.
 */
export function shortHash(seed: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < seed.length; i += 1) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, '0').slice(0, 7);
}

export const upstreamHash = (index: number): string => shortHash(`upstream:${commits.length - index}`);
export const facetHash = (identity: Identity, index: number): string =>
  shortHash(`${identity.id}:${commits.length - index}`);

/** Summary counters for a facet. */
export function summary(identity: Identity): { folders: number; commits: number } {
  return {
    folders: folders.filter((folder) => roleOn(identity, folder.scope) !== null).length,
    commits: commits.filter((commit) => commitVisibleTo(commit, identity)).length,
  };
}
