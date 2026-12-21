# Public website structure

Derived from the market research in `reports/GitFacet market and value.md` (December 2026).
The pages live in the `web/app/(site)/` route group, which shares the brand layout, header and footer
without adding a URL segment. They are public (see `web/proxy.ts`), and their first path segments are
reserved so no workspace can take them (`RESERVED_WORKSPACE_SLUGS` in `web/lib/workspace-paths.ts`).

## Positioning in one line

Markdown in git is already the default company brain for people and AI agents. GitFacet adds the
missing piece: read permissions per folder, history included, enforced at clone time over plain git.

## Audiences

| Audience | Role in the sale | What they need to read |
|---|---|---|
| CTO, Head of AI, platform lead at a 20–500 person AI-native company | Champion | Agents get exactly the context they may read, with plain git, no new protocol |
| CISO, security or compliance lead | Approver, can block | Bounded blast radius, access review as a diff, SOC 2 evidence, self-hosting |
| Handbook-first company (GitLab, PostHog style) | Champion | One repository instead of a public and an internal one |

## Sitemap

| Path | Page | Goal | Status |
|---|---|---|---|
| `/home` | Home | Product-first story for every team: knowledge, skills and artifacts shared with permissions, in any AI; routes developers to `/product/developers` | Built |
| `/product/developers` | Solutions: developers | The technical pitch, formerly the home page: Git server, `.permissions`, MCP, filtered clones | Built |
| `/manifesto` | Manifesto | Why GitFacet exists, in one statement, then the full comparison table | Built |
| `/product/knowledge-base` | Product: knowledge base | Merge public and internal handbooks, publish a facet as the intranet | Built |
| `/product/permissions` | Product: permissions | The `.permissions` model: roles, inheritance, groups, push checks | Built |
| `/product/agents` | Product: agents | First wedge: skills, AGENTS.md and docs, one facet per agent | Built |
| `/product/security` | Product: security, "SOC 2-ready knowledge management" | Approver page: control mapping, roadmap, limits | Built |
| `/compare` | Compare | GitFacet vs wikis, enterprise AI search, DIY git | Removed: the table lives on the home and manifesto pages |
| `/guides` | Onboarding and migration guides | Choose a starting point, learn how portable memory works and browse the FAQ | Built |
| `/guides/[slug]` | Six setup tutorials | Start fresh or move from Notion, chat, a local agent, one repository or several, with or without a coding agent | Built |
| `/docs` | Documentation | Existing | Exists |
| `/pricing` | Pricing | Open-source free, hosted per human seat, agents not metered | Later: price not validated |
| `/customers` | Case studies | Proof | Later: no customers to cite yet |

## Navigation

The header and mobile menu link to Manifesto, Product, Solutions, Pricing, Guides, Docs and GitHub, alongside Sign in and Create a workspace. The desktop header shows GitHub with a live star count when GitHub is reachable. Below 62rem the navigation collapses into the mobile menu. The footer includes GitHub and the guides alongside the product and solution pages.

## Home page, section by section

The home page speaks to every team, technical or not. The developer pitch lives at `/product/developers`, which GitHub, the docs and the CLI should link to.

1. **Hero.** "Share your team's knowledge, skills and artifacts. Control who uses what." Visual: an assistant answering within the reader's permissions. Calls to action: create your workspace, see how permissions work.
2. **How teams use GitFacet.** Three cards: share the work your AI makes (`/product/agents`), keep it organised with folders and permissions (`/product/permissions`), review changes before they land (`/product/security`).
3. **Story.** Share, with permissions, in any AI, with history: one chapter each.
4. **Under the hood.** "It's just Git": a filtered clone, linking to `/product/developers`.
5. **Closing call to action.**

## Claims we may and may not make

- Per-file rules (`files:` in `.permissions`) are refused at push time today: never show them in examples or claim rules "down to a single file".
- "SOC 2-ready knowledge management" is the security page title: it means the controls map to SOC 2, not that a customer is certified by using GitFacet. Keep the control table with its "Coming" rows next to it.
- Say "helps you meet and evidence SOC 2 CC6, CC8 and C1 for your company knowledge". Never "SOC 2 compliant".
- Say "bounds what an agent can leak". Never "prevents prompt injection".
- The read access log and the access-review export are not built yet. Present them as coming, not as available.
- Revoked access does not erase content already cloned. Say so on the security page.

## Development preview

`/home` sends signed-in users to their workspace. In development, `/home?preview` shows the page anyway.
The other marketing pages never redirect.
