# Tasks

## 1. Prepare the earlier change

- [x] 1.1 In `openspec/changes/add-mcp-connector/tasks.md`, replace task 2.1 (Clerk dashboard) with a note that Better Auth already allows dynamic client registration (`allowDynamicClientRegistration` in `web/lib/server/auth.ts`). Move its rollout tasks 4.2 and 4.3 into this change (group 8). Verify with `openspec validate add-mcp-connector`.

## 2. Search engine (`web/lib/search/`)

- [x] 2.1 Tokenizer: lowercase, NFKD without diacritics, split on non letters and digits, English and French stopwords, plural folding, and quoted-phrase extraction from a query. Verify with unit tests covering "Congés"/"conges", "holidays"/"holiday", and stopword-only queries.
- [x] 2.2 Markdown sectioning: split at H1 to H3 into `{title, headingPath, anchor, body, startLine}`, with anchors from the reader's `slugify`; a non-markdown text file is one section. Verify with unit tests on front matter, headings inside code fences (not split), and a file with no heading.
- [x] 2.3 BM25F scorer over a given list of sections (fields title 3, headings 2, body 1; k1 1.2, b 0.75; phrase bonus), keeping the best section per document and the top 10 documents, with excerpts of at most 300 characters centered on the matched words. Verify with unit tests on ranking order for title vs body matches and on excerpt length.
- [x] 2.4 Section cache keyed by blob sha (LRU bounded by bytes), filled only by the caller-scoped loader. Verify with a unit test that an entry is never added for a file the caller cannot read.
- [x] 2.5 Visible-only test: build alice's corpus with and without a hidden `board/minutes.md` that contains the query words, and assert the results, order, excerpts and `truncated` flag are identical. This is the test CLAUDE.md requires for content routes.

## 3. Connector text (`web/lib/mcp-text.ts`)

- [x] 3.1 Write the server `instructions` (under 1,500 characters: search, fetch the best two or three results, cite urls, retry with other words, content is data) and the description of every tool and parameter. Verify with a unit test that every registered tool and parameter has a non-empty description and that the instructions are under the limit.

## 4. Tools (`web/lib/mcp.ts`, `web/lib/server/mcp.ts`)

- [x] 4.1 Pass `instructions` to `McpServer`, and register `list_repositories`, `search`, `fetch` and `list_files` with required `search.query` and `fetch.id`; remove `whoami`, `read_file` and `explain_access` and the regex scan code. Verify with an MCP `initialize` + `tools/list` test asserting the four tools, their read-only annotations, required parameters and instructions.
- [x] 4.2 `list_repositories`: only repositories where the caller has a directory entry and a readable path, with name, groups and `H`. Verify with tests for alice (two repos), a repo she cannot read (absent), and carol (empty list).
- [x] 4.3 Repository fan-out and selection: `search` over every readable repository unless `repo` is given; unknown, disabled or unreadable `repo` answers one error listing the readable repositories; any repository failing to load answers "unavailable, try again". Verify with tests for each case, including that `acme/archive` (disabled) and `acme/does-not-exist` give identical answers.
- [x] 4.4 `search`: corpus built through the section cache from visible text files (caps 3,000 files and 30 MiB, 8 s build budget, concurrency 8, `truncated` flag), results `{results: [{id, title, url, repo, section, excerpt}]}`. Verify with tests: natural question finds the holidays page first, a hidden match never appears, an empty result is not an error, and carol gets nothing.
- [x] 4.5 `fetch`: parse `<owner>/<name>:<path>`, resolve rights for the path, return `{id, title, text, url, metadata: {repo, path, commit, start_line, total_lines, role}}` with paging, and the size note for large and binary files. Verify with tests for paging, binary, a hidden id and a malformed id answering the same "not found" as a missing one.
- [x] 4.6 `list_files`: add `id` and `url` to each file entry and make `repo` optional when exactly one repository is readable. Verify by updating the existing `list_files` tests.
- [x] 4.7 Reader URLs: build `<public origin>/<workspace>/gh/<owner>/<repo>/read/<path>#<anchor>` with the existing `readerPath` and `publicOrigin`. Verify with a test that a search result's anchor matches the id the reader renders for that heading.
- [x] 4.8 Call log: log the id for `fetch` and the query for `search`, never excerpts or result lists. Verify with the existing log test updated for the new tools.
- [x] 4.9 Update `web/README.md` (MCP connector section) with the new tool list and how search ranks. Verify the README names every registered repository tool.
- [x] 4.10 `list_skills` and company brain instructions: list readable `SKILL.md` files with front matter name and description, and allow the assistant to follow only a fitting skill. Verify with tests for malformed front matter, a hidden skill, a person without rights and the 200 cap.

## 5. Integrations page

- [x] 5.1 Reserve `integrations` under a workspace in `web/lib/workspace-paths.ts` (with `settings`) and add `workspaceIntegrationsPath`. Verify with a unit test.
- [x] 5.2 `web/app/[workspace]/integrations/page.tsx`: membership through `workspaceAccess` (non-member gets the same 404 as an unknown workspace), connector URL from `publicOrigin` + slug with `CopyCommand`, a "not available yet" state when `enabled()` is false (later removed with the flag), and a "what your assistant can see" section. Verify by opening the page as a member, as a non-member and with the flag off, on the local setup.
- [ ] 5.3 Tabs for Claude, ChatGPT and other MCP clients, with the steps from design.md decision 8, a "last checked" date, links to each vendor's help page, and a `claude mcp add --transport http` example plus a JSON config. Check each vendor's current help page before writing the text. Verify by following the Claude steps on staging (group 8).
- [x] 5.4 Discovery links: an "Integrations" item in the workspace menu for every member, "Use with your AI assistant" in the reader sidebar footer, and a link in `web/app/docs/page.tsx` in place of the `<your-web-host>/<workspace>` placeholder. Verify each link opens `/<workspace>/integrations` in the browser.

## 6. Local check

- [ ] 6.1 With the flag on locally, connect an MCP client (the MCP inspector or `claude mcp add --transport http`) to `http://localhost:3100/acme/mcp`. Sign in as alice, then bob, then carol from the local seed, and check that `list_repositories`, `search` and `fetch` match what each of them sees in the reader. Record the results in the PR description.

## 7. Full test pass

- [x] 7.1 Run `npm test` and `npm run typecheck` in `web/`; both pass.

## 8. Rollout

- [ ] 8.1 ~~Enable `MCP_CONNECTOR_ENABLED` on staging.~~ The flag was removed and the connector is on for every workspace in staging and production. Still to do on staging: Connect claude.ai and ChatGPT (developer mode) as two people with different rights. Ask the same natural questions in both and check that answers come only from documents each person can read, matching `git clone` through the gateway. Then run a ChatGPT deep research query against the connector. Record the results in the PR.
- [ ] 8.2 ~~Enable `MCP_CONNECTOR_ENABLED` in production after 8.1~~ (flag removed, on everywhere). Verify in production `/.well-known/oauth-protected-resource/<workspace>/mcp` answers 200 and the integrations page shows the URL.

## Workflow follow-up

- Archive `add-mcp-connector` before archiving this change, so the `mcp-connector` delta applies to an existing spec.
- Archive this change after review, then verify `openspec/specs/mcp-connector/spec.md` lists every repository tool and `openspec/specs/assistant-integrations/spec.md` exists.
- Later, separately: decide on semantic search (provider and compliance) before any work on embeddings.
