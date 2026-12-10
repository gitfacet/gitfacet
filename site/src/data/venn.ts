/*
 * Diagramme de Venn de la landing : géométrie exacte des 7 zones et contenu éditorial.
 * Tout est calculé à la construction du site ; le navigateur ne reçoit que des tracés SVG.
 * Voir DESIGN.md, section « Géométrie du Venn ».
 */

export type CircleId = 'git' | 'skills' | 'auth';
export type ZoneId = 'git' | 'skills' | 'auth' | 'git-skills' | 'auth-skills' | 'git-auth' | 'gitfacet';

interface Point {
  x: number;
  y: number;
}

/* --- Géométrie ----------------------------------------------------------- */

/** Rayon commun des trois cercles (unités du viewBox). */
export const RADIUS = 190;
/** Distance entre deux centres : les centres forment un triangle équilatéral. */
const SPACING = 210;
/** Dimensions du viewBox et barycentre du triangle des centres. */
export const VIEWBOX = { width: 640, height: 600 } as const;
const CENTER: Point = { x: 320, y: 330 };

const round = (n: number): number => Math.round(n * 100) / 100;
const fmt = (p: Point): string => `${round(p.x)} ${round(p.y)}`;

const circumradius = SPACING / Math.sqrt(3);
const inradius = SPACING / (2 * Math.sqrt(3));

/** Centres : Git en haut, Skills en bas à gauche, With authorizations en bas à droite. */
export const centers: Record<CircleId, Point> = {
  git: { x: CENTER.x, y: CENTER.y - circumradius },
  skills: { x: CENTER.x - SPACING / 2, y: CENTER.y + inradius },
  auth: { x: CENTER.x + SPACING / 2, y: CENTER.y + inradius },
};

const distance = (a: Point, b: Point): number => Math.hypot(a.x - b.x, a.y - b.y);

/**
 * Les deux points où se croisent les cercles `a` et `b`.
 * `inner` est celui qui tombe dans le troisième cercle `other`, `outer` l'autre.
 */
function crossings(a: CircleId, b: CircleId, other: CircleId): { inner: Point; outer: Point } {
  const ca = centers[a];
  const cb = centers[b];
  const mid = { x: (ca.x + cb.x) / 2, y: (ca.y + cb.y) / 2 };
  const half = distance(ca, cb) / 2;
  const reach = Math.sqrt(RADIUS * RADIUS - half * half);
  const ux = (cb.x - ca.x) / (2 * half);
  const uy = (cb.y - ca.y) / (2 * half);
  const p1 = { x: mid.x - uy * reach, y: mid.y + ux * reach };
  const p2 = { x: mid.x + uy * reach, y: mid.y - ux * reach };
  const co = centers[other];
  return distance(p1, co) < distance(p2, co) ? { inner: p1, outer: p2 } : { inner: p2, outer: p1 };
}

const X = {
  gitSkills: crossings('git', 'skills', 'auth'),
  gitAuth: crossings('git', 'auth', 'skills'),
  skillsAuth: crossings('skills', 'auth', 'git'),
};

/** Commande d'arc SVG de `from` à `to` sur le cercle `on` (petit arc, ou grand arc si `major`). */
function arc(on: CircleId, from: Point, to: Point, major = false): string {
  const c = centers[on];
  const cross = (from.x - c.x) * (to.y - c.y) - (from.y - c.y) * (to.x - c.x);
  const minorSweep = cross > 0 ? 1 : 0;
  const sweep = major ? 1 - minorSweep : minorSweep;
  return `A ${RADIUS} ${RADIUS} 0 ${major ? 1 : 0} ${sweep} ${fmt(to)}`;
}

/** Zone « un seul cercle » : le cercle `self` privé des deux autres. */
function soloPath(self: CircleId, outA: Point, sideA: CircleId, outB: Point, sideB: CircleId, innerAB: Point): string {
  return [
    `M ${fmt(outA)}`,
    arc(self, outA, outB, true),
    arc(sideB, outB, innerAB),
    arc(sideA, innerAB, outA),
    'Z',
  ].join(' ');
}

/** Zone « deux cercles sur trois » : l'intersection de `a` et `b` privée de `c`. */
function pairPath(a: CircleId, b: CircleId, c: CircleId, outerAB: Point, innerAC: Point, innerBC: Point): string {
  return [`M ${fmt(outerAB)}`, arc(a, outerAB, innerAC), arc(c, innerAC, innerBC), arc(b, innerBC, outerAB), 'Z'].join(' ');
}

/** Tracé du cœur (triangle aux côtés courbes), réutilisé comme emblème de la marque. */
export const corePath = [
  `M ${fmt(X.skillsAuth.inner)}`,
  arc('auth', X.skillsAuth.inner, X.gitAuth.inner),
  arc('git', X.gitAuth.inner, X.gitSkills.inner),
  arc('skills', X.gitSkills.inner, X.skillsAuth.inner),
  'Z',
].join(' ');

/** Cadre serré autour du cœur, pour l'afficher seul (emblème, icône). */
export const coreViewBox = [
  Math.floor(X.gitSkills.inner.x < X.gitAuth.inner.x ? X.gitSkills.inner.x : X.gitAuth.inner.x) - 6,
  Math.floor(X.skillsAuth.inner.y) - 6,
  Math.ceil(Math.abs(X.gitSkills.inner.x - X.gitAuth.inner.x)) + 12,
  Math.ceil(centers.git.y + RADIUS - X.skillsAuth.inner.y) + 12,
].join(' ');

/** Les trois « facettes » du cœur : un secteur par sommet, pour l'effet de pierre taillée. */
export const coreFacets: { id: CircleId; d: string }[] = [
  {
    id: 'git',
    d: `M ${fmt(CENTER)} L ${fmt(X.gitAuth.inner)} ${arc('git', X.gitAuth.inner, X.gitSkills.inner)} Z`,
  },
  {
    id: 'skills',
    d: `M ${fmt(CENTER)} L ${fmt(X.gitSkills.inner)} ${arc('skills', X.gitSkills.inner, X.skillsAuth.inner)} Z`,
  },
  {
    id: 'auth',
    d: `M ${fmt(CENTER)} L ${fmt(X.skillsAuth.inner)} ${arc('auth', X.skillsAuth.inner, X.gitAuth.inner)} Z`,
  },
];

/** Arêtes du cœur (du centre vers chaque sommet), tracées pendant l'animation d'entrée. */
export const coreEdges: string[] = [X.gitAuth.inner, X.gitSkills.inner, X.skillsAuth.inner].map(
  (p) => `M ${fmt(CENTER)} L ${fmt(p)}`,
);

const paths: Record<ZoneId, string> = {
  git: soloPath('git', X.gitSkills.outer, 'skills', X.gitAuth.outer, 'auth', X.skillsAuth.inner),
  skills: soloPath('skills', X.skillsAuth.outer, 'auth', X.gitSkills.outer, 'git', X.gitAuth.inner),
  auth: soloPath('auth', X.gitAuth.outer, 'git', X.skillsAuth.outer, 'skills', X.gitSkills.inner),
  'git-skills': pairPath('git', 'skills', 'auth', X.gitSkills.outer, X.gitAuth.inner, X.skillsAuth.inner),
  'auth-skills': pairPath('skills', 'auth', 'git', X.skillsAuth.outer, X.gitSkills.inner, X.gitAuth.inner),
  'git-auth': pairPath('auth', 'git', 'skills', X.gitAuth.outer, X.skillsAuth.inner, X.gitSkills.inner),
  gitfacet: corePath,
};

/** Point d'ancrage d'un libellé, à `reach` unités du barycentre dans la direction `angle` (degrés, 0 = droite, sens horaire). */
function anchor(angle: number, reach: number): Point {
  const rad = (angle * Math.PI) / 180;
  return { x: round(CENTER.x + Math.cos(rad) * reach), y: round(CENTER.y + Math.sin(rad) * reach) };
}

/* --- Contenu ------------------------------------------------------------- */

export const circles: { id: CircleId; label: string; reference: string; center: Point }[] = [
  { id: 'git', label: 'Git-based', reference: 'Git', center: centers.git },
  { id: 'skills', label: 'Skills', reference: 'Claude Cowork', center: centers.skills },
  { id: 'auth', label: 'With authorizations', reference: 'Notion', center: centers.auth },
];

export interface Zone {
  id: ZoneId;
  /** Numéro affiché (01 à 07), aussi l'ordre de la visite guidée. */
  index: string;
  kind: 'circle' | 'pair' | 'core';
  /** Cercles qui couvrent la zone. */
  circles: CircleId[];
  /** Libellé conceptuel, gardé tel quel. */
  label: string;
  /** Libellé court de l'onglet. */
  tab: string;
  /** Sous-titre du panneau. */
  kicker: string;
  /** Lignes du libellé dans le SVG. */
  svgLines: string[];
  svgNote?: string;
  anchor: Point;
  d: string;
  gain: { title: string; text: string; points?: string[] };
  gap: { title: string; text: string; points?: string[] };
}

export const zones: Zone[] = [
  {
    id: 'git',
    index: '01',
    kind: 'circle',
    circles: ['git'],
    label: 'Git-based',
    tab: 'Git-based',
    kicker: 'Cercle · référence : Git',
    svgLines: ['Git-based'],
    svgNote: 'Git',
    anchor: anchor(-90, 208),
    d: paths.git,
    gain: {
      title: 'Ce que ça apporte',
      text: 'Chaque modification est tracée, relue et réversible, et les fichiers restent de simples fichiers sur votre machine.',
      points: [
        'Historique infalsifiable',
        'Branches et pull requests (demandes de relecture avant fusion)',
        'Local-first : on travaille sur sa copie, même hors ligne',
        'Diff, ligne de commande (CLI), éditeurs habituels',
        'Zéro lock-in : rien n’est enfermé chez un fournisseur',
      ],
    },
    gap: {
      title: 'Ce qui manque, seul',
      text: 'Git ne connaît pas de droits à l’intérieur d’un dépôt : qui peut le cloner lit tout. Et rien n’y est prévu pour des agents IA.',
    },
  },
  {
    id: 'skills',
    index: '02',
    kind: 'circle',
    circles: ['skills'],
    label: 'Skills',
    tab: 'Skills',
    kicker: 'Cercle · référence : Claude Cowork',
    svgLines: ['Skills'],
    svgNote: 'Claude Cowork',
    anchor: anchor(150, 214),
    d: paths.skills,
    gain: {
      title: 'Ce que ça apporte',
      text: 'Des agents IA de code qui travaillent directement sur la base de connaissance de l’entreprise.',
      points: [
        'Agents IA de code, capables de lire, écrire et exécuter',
        'Skills réutilisables : une procédure écrite une fois, rejouée à la demande',
        'Automatisation au plus près des documents, sans copier-coller',
      ],
    },
    gap: {
      title: 'Ce qui manque, seul',
      text: 'Un agent lit tout ce que contient son dossier de travail. Sans cloisonnement ni historique fiable, il faut choisir entre le brider et tout lui montrer.',
    },
  },
  {
    id: 'auth',
    index: '03',
    kind: 'circle',
    circles: ['auth'],
    label: 'With authorizations',
    tab: 'With authorizations',
    kicker: 'Cercle · référence : Notion',
    svgLines: ['With', 'authorizations'],
    svgNote: 'Notion',
    anchor: anchor(30, 214),
    d: paths.auth,
    gain: {
      title: 'Ce que ça apporte',
      text: 'Chacun ne voit que ce qui le concerne, et l’entreprise peut tout ranger au même endroit sans crainte.',
      points: [
        'Droits d’accès granulaires, dossier par dossier',
        'Confidentialité des sujets sensibles (salaires, RH, juridique)',
        'Séparation étanche entre équipes et entre agents',
      ],
    },
    gap: {
      title: 'Ce qui manque, seul',
      text: 'Dans un outil hébergé classique, ces droits s’arrêtent à la porte de l’outil : pas de dépôt Git, pas d’agents de code qui travaillent sur les fichiers.',
    },
  },
  {
    id: 'git-skills',
    index: '04',
    kind: 'pair',
    circles: ['git', 'skills'],
    label: 'Coding agent as company brain',
    tab: 'Git-based + Skills',
    kicker: 'Intersection · Git-based + Skills',
    svgLines: ['Coding agent', 'as company', 'brain'],
    anchor: anchor(210, 126),
    d: paths['git-skills'],
    gain: {
      title: 'Ce que ça donne',
      text: 'Des agents IA puissants branchés sur un dépôt Git unifié : toute la connaissance de l’entreprise, versionnée, à portée d’agent.',
    },
    gap: {
      title: 'Ce qui manque',
      text: 'Aucune isolation granulaire. Chaque humain et chaque agent voit tout le dépôt : salaires, RH, juridique, secrets.',
    },
  },
  {
    id: 'auth-skills',
    index: '05',
    kind: 'pair',
    circles: ['auth', 'skills'],
    label: 'Classic company brain (GBrain, etc.)',
    tab: 'With authorizations + Skills',
    kicker: 'Intersection · With authorizations + Skills',
    svgLines: ['Classic', 'company brain', '(GBrain, etc.)'],
    anchor: anchor(90, 126),
    d: paths['auth-skills'],
    gain: {
      title: 'Ce que ça donne',
      text: 'Des permissions et des assistants IA réunis dans une interface hébergée, prête à l’emploi.',
    },
    gap: {
      title: 'Ce qui manque',
      text: 'Un silo SaaS propriétaire : pas de Git, pas de branches ni de pull requests, pas de clone local, pas d’outillage standard en ligne de commande ou dans l’éditeur.',
    },
  },
  {
    id: 'git-auth',
    index: '06',
    kind: 'pair',
    circles: ['git', 'auth'],
    label: 'Multiple Git repos',
    tab: 'Git-based + With authorizations',
    kicker: 'Intersection · Git-based + With authorizations',
    svgLines: ['Multiple', 'Git repos'],
    anchor: anchor(-30, 126),
    d: paths['git-auth'],
    gain: {
      title: 'Ce que ça donne',
      text: 'On bricole des droits en découpant l’entreprise en dizaines de dépôts séparés : un dépôt par équipe, par sujet, par niveau de confidentialité.',
    },
    gap: {
      title: 'Ce qui manque',
      text: 'Le contexte est éclaté, les liens et les réorganisations cassent d’un dépôt à l’autre, et brancher des skills ou des agents IA sur l’ensemble devient un enfer d’orchestration.',
    },
  },
  {
    id: 'gitfacet',
    index: '07',
    kind: 'core',
    circles: ['git', 'skills', 'auth'],
    label: 'GitFacet',
    tab: 'GitFacet',
    kicker: 'Centre · les trois à la fois',
    svgLines: ['GitFacet'],
    anchor: { x: CENTER.x, y: CENTER.y },
    d: paths.gitfacet,
    gain: {
      title: 'Ce que c’est',
      text: 'Un seul dépôt Git. Des fichiers .permissions par dossier. Chaque humain et chaque agent IA reçoit sa propre facette filtrée — arborescence et historique compris, sans aucune fuite.',
    },
    gap: {
      title: 'Pourquoi l’équation est résolue',
      text: 'Les trois exigences tiennent ensemble, sans compromis sur aucune.',
      points: [
        'Git-based : un vrai dépôt, cloné et poussé avec les commandes git habituelles',
        'Skills : chaque agent travaille dans sa facette comme dans n’importe quel dépôt',
        'With authorizations : les droits par dossier sont appliqués à chaque clone et vérifiés à chaque push',
      ],
    },
  },
];

/** Zone affichée à l'arrivée sur la page. */
export const DEFAULT_ZONE: ZoneId = 'gitfacet';
