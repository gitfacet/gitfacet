# GitFacet landing page design

Art direction: **"Facet / architectural prism"**. The page looks like an architect's drawing
sheet: cool paper (drafting film), ink, a precision grid, three primary pigments. It tells
a single idea, carried by an interactive Venn diagram: GitFacet is the intersection of
three requirements that today you can only get two at a time.

## Principles

1. **Content first:** all text is in the rendered HTML. The page stays readable and complete
   without JavaScript (the 7 Venn zones are then all expanded) and without animation.
2. **No raw values outside tokens:** colors, sizes, spacing, fonts, durations
   go through the variables in `src/styles/tokens.css`. Only exceptions: the internal dimensions
   of the SVGs (drawing units) and the sequencing delays of the animations.
3. **A single source for the example:** `src/data/facets.ts` describes the `.permissions` files
   and computes the roles with the specification's algorithm. The hero prism, the viewer,
   the displayed files and the terminal all derive from it: they cannot contradict each other.
4. **Light and dark:** the theme follows the system preference (`prefers-color-scheme`). The
   dark theme only redefines colors.
5. **Accessibility:** AA contrast at minimum (AAA for body text), visible focus,
   hierarchical headings, everything usable with the keyboard, reduced motion respected.

## Files

| File | Role |
| --- | --- |
| `src/styles/tokens.css` | Design tokens (CSS variables). The only file to change for a new theme. Exported to `brand/tokens.json` by `npm run tokens`. |
| `src/styles/components.css` | Reusable components: role badges, status callouts, fields, cards, pigment dots. |
| `src/styles/brand.css` | Layout of the `/brand` page. |
| `src/pages/brand.astro` | Living brand and design system page (`/brand`). |
| `brand/` | Brand guide (`brand/README.md`), generated tokens, logo generator. |
| `public/brand/` | Logo, mark, app icon and social card (SVG). |
| `src/styles/fonts.css` | Declaration of the two self-hosted fonts. |
| `src/styles/global.css` | Base, layout, header, hero, buttons, sections, footer. |
| `src/styles/venn.css` | Venn diagram: zone states, tabs, panel, entrance animation. |
| `src/styles/facets.css` | "1 repository → N facets" viewer. |
| `src/styles/prism.css` | Hero illustration (beam → prism → facets). |
| `src/styles/code.css` | Code cards (`.permissions`, terminal). |
| `public/noscript.css` | Loaded only without JavaScript: expands the 7 Venn panels. |
| `src/data/venn.ts` | Exact geometry of the 7 zones and the diagram's text. |
| `src/data/facets.ts` | Example data set: `.permissions` files, identities, tree, commits, role computation. |
| `src/components/Venn.astro` | Venn SVG, tabs, panels and interaction script. |
| `src/components/FacetViewer.astro` | Facet viewer (no script). |
| `src/components/HeroPrism.astro` | Hero illustration, computed from the same permissions. |
| `src/components/PermissionsExample.astro` | Generated `.permissions` files and `gfct` terminal. |
| `src/components/BrandMark.astro` | Emblem: the heart of the Venn. |
| `src/layouts/Base.astro` | HTML skeleton (metadata, font preloading, `noscript` link). |
| `src/pages/index.astro` | Assembly of the landing page. |
| `public/favicon.svg` | Site icon (same emblem). |

## Tokens

- **Paper and ink:** `--color-bg` (paper), `--color-surface` (light paper), `--color-sunken`,
  `--color-text` (ink), `--color-muted`, `--color-line`, `--color-line-strong`, `--color-grid`
  (watermark grid), `--color-on-ink` (text set on a solid ink fill).
- **Three pigments**, one per Venn circle, each in a "stroke" version and a "text" version
  (darker in the light theme, for contrast): `--color-git` (vermilion), `--color-skills`
  (cobalt), `--color-auth` (ochre). They are used only to designate these three notions; the roles
  `admin`, `write`, `read` are told apart by visual weight (solid, outline, dotted).
- **Code:** `--color-code-*`. Code blocks are dark in both themes.
- **Typography:** `--font-sans` (Archivo, a variable-width font), `--font-mono`
  (JetBrains Mono), `--text-xs` to `--text-3xl`, `--leading-*`, `--weight-*`. Character
  width is set with `--stretch-narrow` (labels), `--stretch-normal` (text) and
  `--stretch-wide` (headings): it is what gives headings their signage look.
- **Spacing:** `--space-1` to `--space-24`.
- **Layout:** `--content-width`, `--gutter`, `--grid-cell` (grid pitch), `--radius`
  (2 px: nearly sharp corners), `--border-width`, `--border-strong`, `--offset-shadow` (hard,
  offset drop shadow, no blur).
- **Motion:** `--ease-out`, `--ease-in-out`, `--duration-fast`, `--duration`,
  `--duration-slow`, `--tour-step` (duration of one guided-tour step; must stay equal to
  `TOUR_STEP_MS` in `Venn.astro`).

### Measured contrast

WCAG contrast ratio of text on its background, taken on the less favorable of the two backgrounds
(`--color-bg` and `--color-surface`). Thresholds: 4.5 for level AA, 7 for level AAA.

| Text color | Light | Dark |
| --- | --- | --- |
| Body text (`--color-text`) | 16.3 | 15.4 |
| Secondary text (`--color-muted`) | 7.9 | 7.8 |
| Vermilion (`--color-git-text`) | 6.8 | 7.3 |
| Cobalt (`--color-skills-text`) | 9.2 | 9.3 |
| Ochre (`--color-auth-text`) | 6.9 | 9.5 |
| Text on ink (`--color-on-ink` on `--color-text`) | 15.8 | 16.5 |
| Code: text, comment, key, string (on `--color-code-bg`) | 7.6 to 15.0 | 8.3 to 16.3 |

The "stroke" pigments (`--color-git`, `--color-skills`, `--color-auth`) only color
strokes and fills, never text; they exceed 3:1 on both backgrounds (3.6 at minimum).

## Fonts

Archivo (headings and text) and JetBrains Mono (code, labels), both under the free
SIL Open Font License 1.1. They come from the npm packages `@fontsource-variable/archivo` and
`@fontsource-variable/jetbrains-mono`, pinned to an exact version. `fonts.css` references
only the Latin character set; Vite copies the two `.woff2` files into `/_astro/` with a
fingerprinted name. No request goes to another domain. Tree drawings and
arrows are made in CSS or SVG, not with special characters missing from that set.

## Venn geometry

Everything is computed at site build time in `src/data/venn.ts`; the browser only receives
paths.

- **Frame:** `viewBox` of 640 × 600. Three circles of radius 190, whose centers form an
  equilateral triangle with side 210 around the point (320, 330). `Git-based` at the top, `Skills` at
  the bottom left, `With authorizations` at the bottom right.
- **7 exact zones, no overlap:** each zone is a closed path made of circular arcs,
  built from the six points where the circles cross (for each pair: an
  "inner" point, located inside the third circle, and an "outer" point).
  - 3 "single circle" zones: one large outer arc and two small arcs.
  - 3 "two circles out of three" zones: three small arcs.
  - 1 heart: a triangle with curved sides between the three inner points.
  One zone = one clickable element. No mask or `clipPath` is needed.
- **Rendering:** tinted fill for the single circles; two-color hatching (the two pigments
  involved, oriented toward the center) for the intersections, which are dead ends; solid
  ink cut into three facets for the `GitFacet` heart.
- **Labels:** placed by angle and distance from the center. On small screens, the long
  labels of the intersections give way to their number (04, 05, 06); the full label
  stays in the tabs and the panel. The markers (number, reference) grow in two
  steps (40rem then 26rem) to stay above 8.5 px on screen down to 320 px wide.
- **Emblem:** `BrandMark.astro` and `favicon.svg` reuse the heart's path.

## Venn states and interactions

- **Displayed zone:** class `is-active` on the zone, its outline, its label, its tab and
  its panel. The other zones are muted.
- **Circles:** class `is-on` on the circles that cover the displayed zone (solid, thick
  stroke); the others switch to dotted. This shows what is missing.
- **Mouse:** hovering a zone displays it temporarily, clicking selects it.
- **Keyboard:** the 7 tabs form a tab list (`tablist`): `Tab` to enter it,
  arrows, `Home`, `End` to change zone, `Enter` or `Space` to select. The
  panel is a `tabpanel` linked to its tab.
- **Guided tour:** previous / next buttons, and a toggle button (`aria-pressed`) that
  steps through zones 01 to 07, one every `--tour-step`. Any action stops it.
- **Without JavaScript:** the tabs are plain anchor links and `noscript.css` shows the
  7 panels one after another.

## Facet viewer

Four radio buttons (`@direction`, `@finance`, `@produit`, `compta-bot`) and the CSS selector
`:has()`: not a single line of script. Each row carries the `hide-<identity>` classes of the
identities that cannot see it; when the matching button is checked, the row collapses
in the "facet" column and is struck through in the "full repository" column. A summary table
lists all roles; it also serves as a fallback for a browser without `:has()`.

## Animations

| Sequence | Flow | Trigger |
| --- | --- | --- |
| Hero prism | the beam draws itself, the prism appears, the 4 facets leave one after another | on load |
| Venn entrance | 1. the circles converge while drawing themselves; 2. the zones fill from the outside in; 3. the `GitFacet` heart lights up while rotating and its edges draw themselves | when the diagram scrolls into view |
| Zone change | fade of the fills, zone outline, cascading rise of the panel | selection or hover |
| Guided tour | progress bar under the current tab | "Guided tour" button |
| Identity change | forbidden rows collapse, roles slide into place | radio button |

Rules:

- Entrance animations have no permanent hidden state: if the script does not run, they
  play on load and the page ends in its normal state.
- `@media (prefers-reduced-motion: reduce)` removes all animations and transitions: the
  page is displayed directly in its final state, and the guided tour changes zone with no effect.

## Constraints for any future change

- **Content Security Policy (CSP, the browser rules on what the page may load):** `nginx.conf`
  forbids scripts and styles written directly in the HTML, and any resource from another domain.
  - Styles: in a `.css` file or a component `<style>` block. Never a
    `style="..."` attribute, never `element.style` in a script: states go through classes
    and `data-*` / `aria-*` attributes.
  - Scripts: only ordinary `<script>` tags in an `.astro` component. No
    `is:inline`. `astro.config.mjs` sets `vite.build.assetsInlineLimit: 0`, otherwise Astro
    would copy small scripts into the page.
  - Fonts and images: served by the site itself.
- `scripts/ci.sh` rejects an `index.html` that contains inline style or script.
- **`.permissions` examples:** folder granularity (ADR-001). Only the keys `version: 2`,
  `inherit` and `grants` exist; no `files:`, `push_mode`, `history_on_grant`, nor any
  principal starting with `agent-`. `src/data/facets.ts` fails the site build
  if an example leaves this format.
