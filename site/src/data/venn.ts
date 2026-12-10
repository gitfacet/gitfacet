/*
 * Landing page Venn diagram: exact geometry of the 7 regions and editorial copy.
 * Everything is computed at build time; the browser only receives SVG paths.
 * See DESIGN.md, section "Venn Geometry".
 */

export type CircleId = 'git' | 'skills' | 'auth';
export type ZoneId = 'git' | 'skills' | 'auth' | 'git-skills' | 'auth-skills' | 'git-auth' | 'gitfacet';

interface Point {
  x: number;
  y: number;
}

/* --- Geometry ------------------------------------------------------------ */

/** Shared radius of the three circles (viewBox units). */
export const RADIUS = 190;
/** Distance between any two centers: the centers form an equilateral triangle. */
const SPACING = 210;
/** viewBox dimensions and centroid of the triangle of centers. */
export const VIEWBOX = { width: 640, height: 600 } as const;
const CENTER: Point = { x: 320, y: 330 };

const round = (n: number): number => Math.round(n * 100) / 100;
const fmt = (p: Point): string => `${round(p.x)} ${round(p.y)}`;

const circumradius = SPACING / Math.sqrt(3);
const inradius = SPACING / (2 * Math.sqrt(3));

/** Centers: Git at top, Skills at bottom-left, With authorizations at bottom-right. */
export const centers: Record<CircleId, Point> = {
  git: { x: CENTER.x, y: CENTER.y - circumradius },
  skills: { x: CENTER.x - SPACING / 2, y: CENTER.y + inradius },
  auth: { x: CENTER.x + SPACING / 2, y: CENTER.y + inradius },
};

const distance = (a: Point, b: Point): number => Math.hypot(a.x - b.x, a.y - b.y);

/**
 * The two intersection points of circles `a` and `b`.
 * `inner` lies inside the third circle `other`, `outer` lies outside.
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

/** SVG arc command from `from` to `to` on circle `on` (minor arc, or major arc if `major`). */
function arc(on: CircleId, from: Point, to: Point, major = false): string {
  const c = centers[on];
  const cross = (from.x - c.x) * (to.y - c.y) - (from.y - c.y) * (to.x - c.x);
  const minorSweep = cross > 0 ? 1 : 0;
  const sweep = major ? 1 - minorSweep : minorSweep;
  return `A ${RADIUS} ${RADIUS} 0 ${major ? 1 : 0} ${sweep} ${fmt(to)}`;
}

/** Single-circle region: circle `self` minus the other two. */
function soloPath(self: CircleId, outA: Point, sideA: CircleId, outB: Point, sideB: CircleId, innerAB: Point): string {
  return [
    `M ${fmt(outA)}`,
    arc(self, outA, outB, true),
    arc(sideB, outB, innerAB),
    arc(sideA, innerAB, outA),
    'Z',
  ].join(' ');
}

/** Two-of-three region: intersection of `a` and `b` minus `c`. */
function pairPath(a: CircleId, b: CircleId, c: CircleId, outerAB: Point, innerAC: Point, innerBC: Point): string {
  return [`M ${fmt(outerAB)}`, arc(a, outerAB, innerAC), arc(c, innerAC, innerBC), arc(b, innerBC, outerAB), 'Z'].join(' ');
}

/** Core path (curved triangle), reused as the brand emblem. */
export const corePath = [
  `M ${fmt(X.skillsAuth.inner)}`,
  arc('auth', X.skillsAuth.inner, X.gitAuth.inner),
  arc('git', X.gitAuth.inner, X.gitSkills.inner),
  arc('skills', X.gitSkills.inner, X.skillsAuth.inner),
  'Z',
].join(' ');

/** Tight frame around the core, for standalone rendering (emblem, favicon). */
export const coreViewBox = [
  Math.floor(X.gitSkills.inner.x < X.gitAuth.inner.x ? X.gitSkills.inner.x : X.gitAuth.inner.x) - 6,
  Math.floor(X.skillsAuth.inner.y) - 6,
  Math.ceil(Math.abs(X.gitSkills.inner.x - X.gitAuth.inner.x)) + 12,
  Math.ceil(centers.git.y + RADIUS - X.skillsAuth.inner.y) + 12,
].join(' ');

/** The three "facets" of the core: one wedge per vertex, for a cut-gem look. */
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

/** Core edges (from center to each vertex), drawn during the entrance animation. */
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

/** Anchor point for a label, `reach` units from the centroid along `angle` (degrees, 0 = right, clockwise). */
function anchor(angle: number, reach: number): Point {
  const rad = (angle * Math.PI) / 180;
  return { x: round(CENTER.x + Math.cos(rad) * reach), y: round(CENTER.y + Math.sin(rad) * reach) };
}

/* --- Content ------------------------------------------------------------- */

export const circles: { id: CircleId; label: string; reference: string; center: Point }[] = [
  { id: 'git', label: 'Git-based', reference: 'Git', center: centers.git },
  { id: 'skills', label: 'Skills', reference: 'Claude Cowork', center: centers.skills },
  { id: 'auth', label: 'With authorizations', reference: 'Notion', center: centers.auth },
];

export interface Zone {
  id: ZoneId;
  /** Displayed number (01 to 07), also the guided-tour order. */
  index: string;
  kind: 'circle' | 'pair' | 'core';
  /** Circles covering this region. */
  circles: CircleId[];
  /** Conceptual label, preserved as-is. */
  label: string;
  /** Short tab label. */
  tab: string;
  /** Panel kicker. */
  kicker: string;
  /** Label lines inside the SVG. */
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
    kicker: 'Circle · reference: Git',
    svgLines: ['Git-based'],
    svgNote: 'Git',
    anchor: anchor(-90, 208),
    d: paths.git,
    gain: {
      title: 'What it brings',
      text: 'Every change is tracked, reviewed, and reversible, and files remain plain files on your machine.',
      points: [
        'Tamper-evident history',
        'Branches and pull requests (review before merge)',
        'Local-first: work on your copy, even offline',
        'Diff, CLI, and your everyday editors',
        'Zero lock-in: nothing is trapped inside a vendor',
      ],
    },
    gap: {
      title: 'What is missing on its own',
      text: 'Git has no permissions inside a repository: anyone who can clone reads everything. And nothing in it is designed for AI agents.',
    },
  },
  {
    id: 'skills',
    index: '02',
    kind: 'circle',
    circles: ['skills'],
    label: 'Skills',
    tab: 'Skills',
    kicker: 'Circle · reference: Claude Cowork',
    svgLines: ['Skills'],
    svgNote: 'Claude Cowork',
    anchor: anchor(150, 214),
    d: paths.skills,
    gain: {
      title: 'What it brings',
      text: 'Coding AI agents working directly on the company’s knowledge base.',
      points: [
        'Coding AI agents able to read, write, and execute',
        'Reusable skills: write a procedure once, replay it on demand',
        'Automation right next to the documents, without copy-pasting',
      ],
    },
    gap: {
      title: 'What is missing on its own',
      text: 'An agent reads everything in its working directory. Without isolation or trustworthy history, you must choose between crippling it and showing it everything.',
    },
  },
  {
    id: 'auth',
    index: '03',
    kind: 'circle',
    circles: ['auth'],
    label: 'With authorizations',
    tab: 'With authorizations',
    kicker: 'Circle · reference: Notion',
    svgLines: ['With', 'authorizations'],
    svgNote: 'Notion',
    anchor: anchor(30, 214),
    d: paths.auth,
    gain: {
      title: 'What it brings',
      text: 'Everyone sees only what concerns them, so the company can keep everything in one place without fear.',
      points: [
        'Granular folder-by-folder access control',
        'Confidentiality for sensitive topics (salaries, HR, legal)',
        'Airtight separation between teams and between agents',
      ],
    },
    gap: {
      title: 'What is missing on its own',
      text: 'In a traditional hosted tool, those permissions stop at the app’s walls: no Git repository, no coding agents working directly on files.',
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
      title: 'What you get',
      text: 'Powerful AI agents connected to a unified Git repository: all company knowledge, versioned and within an agent’s reach.',
    },
    gap: {
      title: 'What is missing',
      text: 'Zero granular isolation. Every human and every agent sees the entire repository: salaries, HR, legal, secrets.',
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
      title: 'What you get',
      text: 'Permissions and AI assistants bundled inside a turnkey hosted interface.',
    },
    gap: {
      title: 'What is missing',
      text: 'A proprietary SaaS silo: no Git, no branches or pull requests, no local clone, no standard CLI or editor tooling.',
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
      title: 'What you get',
      text: 'You hack permissions by splitting the company into dozens of separate repositories: one per team, topic, or confidentiality tier.',
    },
    gap: {
      title: 'What is missing',
      text: 'Context is fragmented, links and reorganizations break across repositories, and wiring skills or AI agents across all of them becomes an orchestration nightmare.',
    },
  },
  {
    id: 'gitfacet',
    index: '07',
    kind: 'core',
    circles: ['git', 'skills', 'auth'],
    label: 'GitFacet',
    tab: 'GitFacet',
    kicker: 'Center · all three at once',
    svgLines: ['GitFacet'],
    anchor: { x: CENTER.x, y: CENTER.y },
    d: paths.gitfacet,
    gain: {
      title: 'What it is',
      text: 'One Git repository. Per-folder .permissions files. Every human and every AI agent gets their own filtered facet — tree and history included, with zero leaks.',
    },
    gap: {
      title: 'Why the equation is solved',
      text: 'All three requirements hold together, with no compromise on any of them.',
      points: [
        'Git-based: a real repository, cloned and pushed with standard git commands',
        'Skills: every agent works in its facet just like any other repository',
        'With authorizations: per-folder permissions are enforced on every clone and verified on every push',
      ],
    },
  },
];

/** Default region shown on page load. */
export const DEFAULT_ZONE: ZoneId = 'gitfacet';
