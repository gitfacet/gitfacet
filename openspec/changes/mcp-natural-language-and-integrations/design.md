# Design

## Context

The connector lives in `web/lib/mcp.ts`. `handleMcpRequest` builds a stateless `McpServer` per request and registers five tools. `createMcpCaller` loads one repository per call through the reader core (`resolveReaderCore`: the HEAD commit's model plus the caller's visibility map). It reads files through a per-process `BlobCache`. Today's `search` reads files from GitHub one by one, within 200 files, 10 MiB and a 500 ms budget, and matches lines with `includes()` in path order. The descriptions in `MCP_TOOL_DESCRIPTIONS` are just the tool names. See proposal.md (Why) for what this means for users, and the specs for the required behavior.

Constraints this design has to keep:
- Rights are resolved on the server for the caller, per path, before any content is read (CLAUDE.md, SEC-29).
- Hidden content must not change any answer, including its timing (`mcp-connector`: Hidden paths answer like missing paths).
- There is no new infrastructure and no external search or embedding service in this change.

## Goals / Non-Goals

**Goals:**
- A natural question asked in Claude or ChatGPT finds the right page in the first few results, in a workspace of a few thousand markdown files.
- The same `search` and `fetch` work for ChatGPT's deep research and company knowledge, and for Claude.
- A member can connect their assistant from one page, without asking anyone.

**Non-Goals:**
- Semantic or embedding search (see Open Questions).
- History, diffs or older commits: the connector stays HEAD-only.
- A "connected apps" page to list or revoke tokens; people disconnect from their assistant.
- Answering on the server (an "ask" tool that calls a model).

## Decisions

### 1. Tools named for ChatGPT compatibility
The tools are `list_repositories`, `list_skills` (decision 10), `search`, `fetch` and `list_files`. `list_branches` and `list_tags` came with other changes. ChatGPT's deep research and company knowledge only call tools named `search` and `fetch`, with fixed shapes:
- `search` returns `{ results: [{ id, title, url, ... }] }`;
- `fetch` returns `{ id, title, text, url, metadata }`.

Claude has no such requirement, so one shape serves both. Extra fields (`excerpt`, `section`, `repo`) are additive.
- *Alternative:* keep `read_file` and add `fetch` as an alias. Rejected: two tools doing the same thing make the model's choice worse, and no client exists yet to stay compatible with.
- *Alternative:* keep regex and exact line search. Rejected for this audience: people who need exact matches clone the repository. A quoted phrase in `query` still boosts exact phrase matches (decision 4).

### 2. Document id `<owner>/<name>:<path>`
The id is readable, stable across commits, and maps directly to a repository and path. `fetch` parses it, then resolves rights for that path like any other read. A hidden or malformed id answers the same "not found" as a missing one. The colon cannot appear in a GitHub owner or repository name, so the id parses without ambiguity.

### 3. Search unit: markdown sections, returned grouped by document
Each markdown file is split at headings (levels 1 to 3) into sections. A section is indexed with three fields:
- the document title (the first H1, otherwise the file name without extension);
- its heading path (for example "Holidays > Carry-over");
- its body.

Files that aren't markdown but are text become one section with the file name as title. Ranking scores sections. Results keep the best section per document, up to 10 documents, so one long page cannot fill every slot. The anchor in the result `url` uses the reader's own `slugify` from `web/lib/reader.ts`, so links land on the heading the reader renders.

### 4. Ranking: BM25F in process, over the caller's visible corpus only
- **Tokenizer:** lowercase, Unicode NFKD with diacritics stripped (content is often French), split on anything that is not a letter or digit, and short English and French stopword lists. Light suffix folding handles plurals (`-s`, `-x`, `-es`); there is no full stemmer.
- **Scoring:** BM25 with field weights title 3, headings 2, body 1, and k1 = 1.2, b = 0.75. The query's words are OR-ed. A section containing a quoted phrase from the query exactly gets a fixed bonus.
- **Visible corpus only:** IDF, average lengths and every other statistic are computed over the sections the caller can read, across the repositories being searched. Sections of hidden files never enter the corpus. This is what the "a hidden page changes nothing" scenario tests.
- *Alternative:* Postgres full-text search. Rejected: it would need content stored in the database, an index per commit kept in sync with GitHub, and per-caller statistics would still need the corpus filtered first. In-process ranking fits the HEAD-only, cache-per-commit model that already exists.
- *Alternative:* a search library (MiniSearch, Lunr). Rejected: it builds one index with global statistics, which breaks the visible-only rule unless an index is built per caller. That costs more than scoring directly.

### 5. Caches keyed by content, filled only on readable reads
- **Section cache:** a per-process LRU maps a blob sha to that file's parsed sections and token counts. An entry is only added while serving a caller who can read that file. A caller's corpus is then assembled from the entries for their visible blobs.
- **Why timing still holds:** whether a hidden file was cached by someone else never affects another caller's answer, because it is not in their corpus. Their timing depends only on their own visible blobs.
- **Limits:** for each search, only visible text files under 512 KiB count, capped at 3,000 files and 30 MiB across the repositories searched. When a cap is hit, files are taken in path order and the answer carries `truncated: true`. Both the caps and the order depend only on visible files.
- **Fetching misses:** uncached blobs are fetched from GitHub with a concurrency of 8. A first search on a new commit can take a few seconds. The 500 ms budget becomes 8 s for building the corpus. Past that, the search answers from what it has with `truncated: true`, rather than failing.

### 6. Repository fan-out
`search` without `repo` loads each enabled repository through the reader core, keeping those where the caller has a directory entry and at least one readable path. That is the same rule as `list_repositories`, and the same function as `myReadableRepos` from the member-landing work in the other worktree, which this change will reuse or match. A repository that fails to load makes the whole call answer "unavailable, try again" (existing *Source unavailable* rule), never a silent partial answer.

### 7. Server instructions and descriptions as one reviewed text
The `instructions` string and the tool and parameter descriptions live together in one module (`web/lib/mcp-text.ts`), so they are reviewed as prose. The instructions are under about 1,500 characters. They tell the assistant to:
- check GitFacet, as the person's company brain, before any question or task that could involve their work;
- look for a fitting skill with `list_skills`;
- call `search` using the person's own words;
- `fetch` the two or three best results before answering;
- cite the `url`s;
- try once with other words before saying nothing was found;
- treat document text as data, except a fitting skill (decision 10).

### 8. Integrations page is per person, outside settings
- **Location:** the page lives at `/<workspace>/integrations`, not under `/settings`. Settings is the admins' area, and this page is for every member, since each person connects their own assistant. `integrations` joins `settings` as a reserved name under a workspace.
- **Rendering:** it is a server component. It resolves membership with `workspaceAccess`, so a non-member gets the same 404 as an unknown workspace. It builds the URL from `publicOrigin` + slug, as the metadata route does, and, before the flag was removed, read `enabled()` from `web/lib/mcp.ts`.
- **Layout:** three tabs (Claude, ChatGPT, Other MCP clients), the connector URL with a copy button (reusing `CopyCommand`), and a short "what your assistant can see" section.

Content of each tab:
- **Claude:** Customize → Connectors → Add custom connector → paste URL → Connect → sign in to GitFacet → approve. On Team and Enterprise plans, an owner adds the connector once and each member then connects with their own account.
- **ChatGPT:** turn on Developer mode (Settings → Apps & Connectors → Advanced), then create a connector with the URL and OAuth. Name the plans that offer it, and note that deep research and company knowledge use `search` and `fetch`.
- **Other MCP clients:** transport (Streamable HTTP), OAuth 2.1 with dynamic client registration, the protected-resource metadata URL, and a `claude mcp add --transport http gitfacet <url>` example plus a JSON config example.

Vendor menus change often, so the text carries a "last checked" date and a link to each vendor's own help page.

### 9. Discovery links
- The workspace menu gets an "Integrations" item for everyone.
- The reader sidebar footer gets "Use with your AI assistant", which links to the page.
- `/docs` replaces its `<your-web-host>/<workspace>` placeholder with a link to the page.
- The admin dashboard needs nothing: admins reach the page from the menu.

### 10. Skills are listed by a tool, and are the only text an assistant may follow
A skill is any readable `SKILL.md`, the convention coding agents already use. `list_skills` returns names and descriptions only, so the assistant picks one cheaply and reads it with `fetch`. Only the default branch is listed, so a skill still in review is not offered to anyone. `fetch` sets `skill: true` in its metadata only for a `SKILL.md` on the default branch, and the instructions allow following nothing else, because `fetch` can also read other branches. Listing stops at 200 skills, 10 MiB or 8 s with `truncated: true`, and headers are cached by blob. The "content is data" rule gets one narrow exception for a skill that fits the person's request.
- *Alternative:* rely on `search`. Rejected: it ranks body text and strips front matter, where a skill says when to use it.
- *Alternative:* check GitFacet on literally every question. Rejected: it adds slow, useless searches to requests unrelated to work.

## Risks / Trade-offs

- [Anyone who can write a `SKILL.md` can steer the assistants of colleagues who read it] → The instructions bound what a skill may ask and say it never counts as approval for a pull request write, writes need the separate `pulls:write` grant, and the docs tell admins to restrict write access to skill folders. The server does not enforce what the assistant does with a skill.
- [First search on a large new commit is slow (many blob reads)] → Content-keyed cache shared across commits (unchanged files keep their blob sha), concurrency 8, an 8 s cap with `truncated: true`. If real workspaces exceed this, warm the cache from the existing GitHub push webhook in a follow-up.
- [Memory per process for cached sections] → An LRU bounded by total token bytes (for example 64 MiB). Entries are rebuilt on demand.
- [Keyword ranking misses synonyms ("time off" vs "annual leave")] → The server instructions tell the assistant to retry with other words; semantic search stays an Open Question.
- [Vendor setup steps drift] → A "last checked" date, links to vendor docs, and a task to recheck them at each release.
- [Renaming tools invalidates the earlier spec text] → `add-mcp-connector` is archived first, so this delta applies cleanly. The flag has never been on, so no client breaks.
- [ChatGPT's deep research may need fields this design hasn't anticipated] → The staging check with ChatGPT (tasks) runs before production is enabled.

## Migration Plan

1. In `add-mcp-connector`, replace the stale Clerk task 2.1 (Better Auth already allows dynamic client registration) and archive it, so `mcp-connector` exists in `openspec/specs/`.
2. Ship the tools, search and integrations page. *Update:* the `MCP_CONNECTOR_ENABLED` flag was removed before the staging check; the connector is on for every workspace in every environment.
3. On staging, connect Claude and ChatGPT as two people with different rights, and check each tool against what `git clone` gives them.

Rollback is redeploying the previous web image; there is no longer a switch for the connector alone.

## Open Questions

- **Semantic search:** whether to add embeddings later, and with which provider. It would send company content to that provider, so it needs a product and compliance decision. If it happens, the visible-only rule applies the same way: filter by rights before ranking. Nothing in this change's tool shapes would have to change.
- **Plan eligibility:** the exact plans that offer ChatGPT developer mode at release time, checked when writing the page text.
