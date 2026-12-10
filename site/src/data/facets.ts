/*
 * Jeu d'exemple « 1 dépôt → N facettes » : une seule source pour les fichiers .permissions
 * affichés, le visualiseur de facettes, le prisme du hero et le terminal.
 *
 * Les rôles sont calculés ici avec l'algorithme de la spécification (résolution des droits) :
 * on descend de la racine au dossier, `inherit: false` remet le rôle à zéro, puis on garde le
 * rôle le plus fort parmi les `grants` qui désignent l'identité.
 * Le format des fichiers suit ADR-001 : granularité dossier, clés `version`, `inherit`, `grants`.
 */

export type Role = 'read' | 'write' | 'admin';
export type IdentityId = 'direction' | 'finance' | 'produit' | 'bot';

export interface PermissionsFile {
  /** Dossier qui porte le fichier ('' = racine du dépôt). */
  dir: string;
  version: 2;
  inherit?: boolean;
  grants: Record<string, Role>;
  /** Phrase d'explication affichée sous le fichier. */
  caption: string;
}

export const permissionsFiles: PermissionsFile[] = [
  {
    dir: '',
    version: 2,
    grants: { '@direction': 'admin' },
    caption: 'À la racine : la direction administre tout le dépôt. Personne d’autre n’a de droit par défaut.',
  },
  {
    dir: 'finance',
    version: 2,
    grants: { '@finance': 'write', 'compta-bot': 'read' },
    caption: 'L’équipe finance écrit, le robot comptable lit. La direction garde le rôle admin hérité de la racine.',
  },
  {
    dir: 'finance/salaires',
    version: 2,
    inherit: false,
    grants: { '@direction': 'admin' },
    caption: 'inherit: false coupe l’héritage : seule la direction entre. Pour tous les autres, ce dossier n’existe pas.',
  },
  {
    dir: 'produit',
    version: 2,
    grants: { '@produit': 'write', '@finance': 'read' },
    caption: 'L’équipe produit écrit, la finance lit la feuille de route pour préparer le budget.',
  },
];

/* --- Garde-fou : le format affiché doit rester celui qu'accepte le serveur -------------- */

const ALLOWED_KEYS = new Set(['dir', 'caption', 'version', 'inherit', 'grants']);
/** Même motif que docs/permissions.schema.json : @all, @groupe ou identifiant, jamais « agent-… ». */
const PRINCIPAL = /^(@all|@[a-z0-9][a-z0-9-]*|(?!agent-)[a-z0-9][a-z0-9._-]*)$/;
const ROLES: readonly Role[] = ['read', 'write', 'admin'];

for (const file of permissionsFiles) {
  const where = `${file.dir || '(racine)'}/.permissions`;
  for (const key of Object.keys(file)) {
    if (!ALLOWED_KEYS.has(key)) throw new Error(`${where} : clé interdite « ${key} »`);
  }
  if (file.version !== 2) throw new Error(`${where} : version doit valoir 2`);
  if (file.inherit !== undefined && typeof file.inherit !== 'boolean') {
    throw new Error(`${where} : inherit doit être true ou false`);
  }
  for (const [principal, role] of Object.entries(file.grants)) {
    if (!PRINCIPAL.test(principal)) throw new Error(`${where} : principal invalide « ${principal} »`);
    if (!ROLES.includes(role)) throw new Error(`${where} : rôle inconnu « ${role} »`);
  }
}

/* --- Identités ---------------------------------------------------------------------------- */

export interface Identity {
  id: IdentityId;
  /** Principal tel qu'il s'écrit dans `grants`. */
  principal: string;
  kind: 'humain' | 'agent IA';
  who: string;
}

export const identities: Identity[] = [
  { id: 'direction', principal: '@direction', kind: 'humain', who: 'Un membre de la direction' },
  { id: 'finance', principal: '@finance', kind: 'humain', who: 'Un membre de l’équipe finance' },
  { id: 'produit', principal: '@produit', kind: 'humain', who: 'Un membre de l’équipe produit' },
  { id: 'bot', principal: 'compta-bot', kind: 'agent IA', who: 'Un agent IA de comptabilité' },
];

/* --- Résolution des droits ---------------------------------------------------------------- */

const RANK: Record<Role, number> = { read: 1, write: 2, admin: 3 };

/** Rôle effectif de `principal` sur le dossier `dir` ('' = racine), ou `null` s'il n'en a aucun. */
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

/* --- Arborescence ------------------------------------------------------------------------- */

export interface TreeRow {
  /** Nom affiché. */
  name: string;
  /** Profondeur d'indentation (0 = racine du dépôt). */
  depth: number;
  kind: 'dir' | 'file';
  /** Dossier dont dépend la visibilité de la ligne ('.org' suit une règle à part). */
  scope: string;
  note?: string;
}

/**
 * `.org/` (groupes et super-admins) n'est pas régi par les `grants` : il est lisible par qui
 * lit la racine du dépôt, et seuls les super-admins le modifient.
 */
const ORG = '.org';

export const tree: TreeRow[] = [
  { name: '.org/', depth: 0, kind: 'dir', scope: ORG, note: 'groupes et super-admins' },
  { name: '.permissions', depth: 0, kind: 'file', scope: '' },
  { name: 'direction/', depth: 0, kind: 'dir', scope: 'direction' },
  { name: 'strategie-2027.md', depth: 1, kind: 'file', scope: 'direction' },
  { name: 'finance/', depth: 0, kind: 'dir', scope: 'finance' },
  { name: '.permissions', depth: 1, kind: 'file', scope: 'finance' },
  { name: 'budget-t3.md', depth: 1, kind: 'file', scope: 'finance' },
  { name: 'salaires/', depth: 1, kind: 'dir', scope: 'finance/salaires' },
  { name: '.permissions', depth: 2, kind: 'file', scope: 'finance/salaires' },
  { name: 'grille-2027.md', depth: 2, kind: 'file', scope: 'finance/salaires' },
  { name: 'produit/', depth: 0, kind: 'dir', scope: 'produit' },
  { name: '.permissions', depth: 1, kind: 'file', scope: 'produit' },
  { name: 'feuille-de-route.md', depth: 1, kind: 'file', scope: 'produit' },
];

/** Rôle effectif d'une identité sur une portée (dossier, racine ou `.org`). */
export function roleOn(identity: Identity, scope: string): Role | null {
  if (scope === ORG) return resolveRole(identity.principal, '') ? 'read' : null;
  return resolveRole(identity.principal, scope);
}

/** Les cinq dossiers de l'exemple, dans l'ordre de l'arborescence. */
export const folders: { scope: string; label: string }[] = [
  { scope: ORG, label: '.org/' },
  { scope: 'direction', label: 'direction/' },
  { scope: 'finance', label: 'finance/' },
  { scope: 'finance/salaires', label: 'finance/salaires/' },
  { scope: 'produit', label: 'produit/' },
];

/** Identités qui ne voient pas une portée donnée (sert à masquer les lignes en CSS). */
export function hiddenFor(scope: string): IdentityId[] {
  return identities.filter((identity) => roleOn(identity, scope) === null).map((identity) => identity.id);
}

/* --- Journal de commits ------------------------------------------------------------------- */

export interface Commit {
  message: string;
  /** Portées touchées par le commit. */
  scopes: string[];
}

/** Du plus récent au plus ancien, comme `git log`. */
export const commits: Commit[] = [
  { message: 'Tarifs 2027 : prix publics et marge cible', scopes: ['produit', 'finance'] },
  { message: 'Clôture comptable de novembre', scopes: ['finance'] },
  { message: 'Compte rendu du comité stratégique', scopes: ['direction'] },
  { message: 'Grille salariale 2027', scopes: ['finance/salaires'] },
  { message: 'Budget T3 révisé', scopes: ['finance'] },
  { message: 'Feuille de route 2027', scopes: ['produit'] },
  { message: 'Nomme un second super-admin', scopes: [ORG] },
  { message: 'Initialise les groupes et les droits', scopes: [ORG, '', 'finance', 'finance/salaires', 'produit'] },
];

export const scopeLabel = (scope: string): string => (scope === '' ? '/' : scope === ORG ? '.org/' : `${scope}/`);

/** Un commit apparaît dans une facette s'il touche au moins un chemin que l'identité lit. */
export function commitVisibleTo(commit: Commit, identity: Identity): boolean {
  return commit.scopes.some((scope) => roleOn(identity, scope) !== null);
}

/**
 * Identifiant court de commit, factice mais stable. Chaque facette a les siens : son historique
 * est réécrit pour ne contenir que ce que l'identité peut lire.
 */
export function shortHash(seed: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < seed.length; i += 1) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, '0').slice(0, 7);
}

export const upstreamHash = (index: number): string => shortHash(`amont:${commits.length - index}`);
export const facetHash = (identity: Identity, index: number): string =>
  shortHash(`${identity.id}:${commits.length - index}`);

/** Chiffres de synthèse d'une facette. */
export function summary(identity: Identity): { folders: number; commits: number } {
  return {
    folders: folders.filter((folder) => roleOn(identity, folder.scope) !== null).length,
    commits: commits.filter((commit) => commitVisibleTo(commit, identity)).length,
  };
}
