# Naming & positioning — GitFacet (`gitfacet.com`)

Decision made on **December 9, 2026** for the project so far named `git-acl`.

## Decision adopted

- **Product name:** **GitFacet** (repository working name kept for now: `git-acl`).
- **Main domain:** `gitfacet.com` (checked available via WHOIS on December 9, 2026).
- **Related handles / domains checked free on December 9, 2026:** `gitfacet.io`, GitHub organization/account `github.com/gitfacet`.

## Rationale & technical meaning

- ***Facet* pattern in capability-based security (*Object-Capability Security*, Mark Miller / E language):** a *facet* is a restricted projection of a richer object that only exposes to a caller the subset of authority it is allowed. This describes the gateway exactly: a single master Git repository, projected into filtered and reversible views per human or AI agent.
- **Open ground:** no active collision in the Git / ACL / permissions niche (only minor trace: an old Java module `GitFacet` in JBoss Forge).
- **No awkward pun** in French or in English.

## Points of attention to compensate for in the messaging

1. **First reflex "faceted search":** most developers spontaneously associate *facet* with search filters (Algolia, Elasticsearch) rather than with the *Facet* security pattern. The tagline must therefore immediately establish access control (e.g. *"Per-folder access control for Git — every human and AI agent clones their own filtered facet of the repo"*).
2. **Oral test (*radio test*):** in English, *Git Facet* can be confused orally with *Git Faucet*; in French, watch the spelling without `-te` (`GitFacet`, not `GitFacette`).
3. **`Git*` prefix:** very clear for the technical gateway (developers and AI agents). To be reassessed for the consumer layer if a "Notion in Git" interface is exposed separately to non-technical teams (HR, finance, ops).

## Checked collisions (rejected options + watch list)

The `Git*` prefix is very crowded in this niche; the names below were rejected after checking on December 9, 2026:

| Rejected name | Reason / checked collision |
|---|---|
| `GitScope` | Very clear name in meaning, but taken everywhere: `gitscope.app` (active GitHub security/compliance platform), `gitscope.com` (2017), `gitscope.io` (2016), `github.com/gitscope`, plus several `git-scope` CLIs. |
| `GitFence` | `gitfence.dev` — per-folder/file access control and filtered views for GitHub (contractors / AI agents). **Direct competitor to watch.** |
| `GitSlice` | `gitslice.io` — path-filtered repository slices for AI agents. **Direct neighbor to watch.** |
| `GitVeil` | Rust tool for transparent encryption in Git (`git-crypt` compatible). |
| `GitWard` | CLI tool for encrypting/syncing `.env` files in Git. |
| `Airlock` | `airlock.bot` — security / permissions gateway for AI agents in front of Git and the filesystem. |

## Alternative options still clean (reserve)

If needed for a sub-component or a non-technical interface:
- **Filtered filesystem (`*FS`):** `ScopeFS` (`scopefs.io` and `github.com/scopefs` free; `.com` taken), `VeilFS`, `PrismFS`, `FacetFS`, `BoundFS`, `PermFS`.
- **Tree / Git:** `GitPrism` (`.io` free; `.com` and `gh/GitPRism` taken), `GitBound`, `GitChroot`, `TreeVeil`, `TreeSlice`, `FolioFS`, `GroveFS`.
- **Short brand without `Git*`:** `Lintel`, `Sluice`, `Rootward`, `Cloister`.

## Next actions

- [ ] Buy `gitfacet.com` (and possibly `gitfacet.dev` / `gitfacet.io` as protection).
- [ ] Reserve the GitHub organization `github.com/gitfacet`.
- [ ] Align `README.md` (tagline + reference to the *Facet* pattern) once the domain is bought and PR #2 is merged.
