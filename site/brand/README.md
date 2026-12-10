# GitFacet brand and design system

The living version of this guide is the `/brand` page of the site
([`src/pages/brand.astro`](../src/pages/brand.astro), served at `https://gitfacet.com/brand`). It is
rendered from the real tokens and components, so it is the reference when this file and the page
disagree. Implementation details of the landing page are in [`../DESIGN.md`](../DESIGN.md).

## Contents of this folder

| File | Role |
| --- | --- |
| `README.md` | This guide. |
| `tokens.json` | Every design token in the W3C Design Tokens format, generated from `src/styles/tokens.css` by `npm run tokens`. Dark values are in `$extensions["com.gitfacet"].dark`; the CSS variable name is in `$extensions["com.gitfacet.css"]`. Do not edit by hand: CI (`npm run tokens:check`) fails when it drifts. |
| `build-logos.py` | Regenerates every file in `../public/brand/` (logo, mark, app icon, social card). Text is outlined from Archivo so the files never depend on an installed font. |

Logo files, served at `https://gitfacet.com/brand/<file>`:

| File | Use |
| --- | --- |
| `gitfacet-logo.svg` / `gitfacet-logo-reversed.svg` | Horizontal logo on light / dark grounds. The default. |
| `gitfacet-mark.svg` / `gitfacet-mark-reversed.svg` | Mark alone: favicons, avatars, tight spaces. |
| `gitfacet-mark-color.svg` | The three-pigment mark: illustrations and explanations of the three requirements only. |
| `gitfacet-app-icon.svg` | Square icon (ink ground); platforms apply their own corner mask. |
| `og-card.svg` | 1200 × 630 social card source. Export to PNG before using it as `og:image`. |

## Positioning

**One Git repository. A facet for every person and every AI agent.**

GitFacet is a gateway in front of a company's Git repository. Each identity clones, pulls and
pushes with plain `git`, and receives only the folders it may read, history and commit messages
included. Permissions live in the repository, in `.permissions` files, folder by folder.

GitFacet sits where three requirements meet, which today come only two at a time:
**Git-based** (commits, diffs, merges), **Skills** (a company brain readable by people and AI
agents) and **With authorizations** (per-folder access). The brand is built on that picture.

## Personality

An architect's drawing, not a security dashboard.

- **Precise.** Exact geometry, hard edges, real numbers. Nothing vague, nothing blurred.
- **Plain.** Paper and ink first. Color is rare, so it always means something.
- **Candid.** Say what is hidden, what is refused and why. No fear, no hype.

## Logo

The **Facet** mark is the common core of three circles (radius 190, centres on an equilateral
triangle of side 210), cut into three facets by three radii from its centre. Each facet is bounded
by the arc of one circle: Git at the bottom, Skills on the right, Authorizations on the left.

- **Wordmark:** "GitFacet" in Archivo, weight 800, width 118 %, tracking −0.025 em.
- **Lockup:** mark height = 1.4 × cap height; gap = 0.44 × cap height; caps centred on the mark.
- **Clear space:** half the mark height on every side. **Minimum size:** mark 16 px, logo 96 px wide.
- **Colors:** ink on paper, or paper on ink. The cuts take the ground color. The three-pigment mark
  is reserved for explaining the three requirements.
- **Don't:** rotate the mark, recolor the mono mark, reorder the pigments, add gradients, glows,
  blurred shadows or a padlock, set the wordmark in another typeface, or write "Gitfacet",
  "Git Facet" or "GITFACET". The CLI is `gfct`, always in code style.

## Color

| Group | Tokens | Rule |
| --- | --- | --- |
| Paper and ink | `--color-bg`, `surface`, `sunken`, `line`, `line-strong`, `text`, `muted`, `on-ink` | Most of every screen. |
| Pigments | `--color-git` (vermilion), `--color-skills` (cobalt), `--color-auth` (ochre), each with a `-text` tone | Name the three requirements and nothing else. Stroke tones never color text. |
| Status (app) | `--color-success`, `danger`, `warning`, each with a `-bg` ground | Outcomes of an action. Always with a word or icon. Never a pigment. |
| Code | `--color-code-*` | Code blocks are dark in both themes. |
| Fixed | `--brand-paper`, `--brand-ink` | Logo grounds; identical in both themes. |

Every text color passes WCAG AA against paper and sheet in both themes; most pass AAA. The `/brand`
page computes and shows each ratio at build time.

Roles (`admin`, `write`, `read`) are told apart by visual weight, never by hue: solid, outline,
dashed (`.role-admin`, `.role-write`, `.role-read`; `.role-none` is struck through).

## Type

- **Archivo Variable** for display and text. Its width axis is the signature: headings run wide
  (118 %) and black, body text at normal width, labels narrow.
- **JetBrains Mono Variable** for code, paths, hashes and uppercase labels.
- Both are self-hosted (SIL Open Font License 1.1). Scale: `--text-xs` to `--text-3xl`.

## Shape, space and motion

- Corners almost sharp: `--radius` 2 px. Strong borders 1.5 px ink.
- Elevation is a hard offset shadow, 5 px, no blur (`--offset-shadow`). Buttons lift onto a
  vermilion shadow on hover.
- Spacing on a 4 px base (`--space-1` to `--space-24`); layouts on a 64 px precision grid
  (`--grid-cell`). Body text at most `--measure` (68 ch) wide.
- Illustrations are geometry: circles, arcs, hatching (bicolor hatching marks dead ends). No clip
  art, no stock photos, no padlocks or shields.
- Motion draws: strokes trace in, facets turn into place, with `--ease-out`. Everything is
  skipped under `prefers-reduced-motion`.

## Voice

Short sentences, concrete nouns, real paths and roles. Security is shown by precision, not by
adjectives.

| Write | Not |
| --- | --- |
| Each person clones only the folders they may read, history included. | Military-grade, zero-trust protection for your most sensitive code. |
| Push refused: `finance/salaries/` needs the write role. | Oops! Something went wrong. Please contact your administrator. |
| Put a `.permissions` file in the folder. | Leverage our seamless, AI-powered permission orchestration. |

Vocabulary: **facet** (the filtered view one identity receives), **identity** (a person or an AI
agent), **grant** (one line of a `.permissions` file), **read · write · admin** (lowercase, in that
order), **repository** in headlines and UI ("repo" only in code).

## Using the system in the web app

`web/` should consume `brand/tokens.json` (or copy `src/styles/tokens.css`) rather than define
its own values, and reuse the component classes from `src/styles/components.css` and the button
styles from `src/styles/global.css`.
