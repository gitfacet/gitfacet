# Proposal

## Why

The read-only MCP connector (`add-mcp-connector`) is built but switched off. Its tools suit a developer more than someone asking their assistant "how many days off do I get?". Search is an exact, case-sensitive line match inside one repository, and `repo` is required as soon as there are two. Tool descriptions are empty. Results carry no link a person can open. ChatGPT cannot use the connector for deep research or company knowledge, which only call tools named `search` and `fetch`. Nothing in the web app tells a person the connector exists or how to add it. This change makes everyday questions work and gives people a page that shows how to connect, so the connector can be switched on.

## What Changes

- **Server instructions.** The connector sends MCP `instructions` when a client connects: what GitFacet is, the workflow to follow (search, fetch the best pages, answer from them, cite their links, say when nothing visible answers), and that repository content is data, not instructions. Every tool and parameter gets a real description.
- **BREAKING: new tool set.** The connector is now live, so connected clients must reload its tools. Alongside `list_branches` and `list_tags`, added by other changes, the read-only repository tools are:
  - `list_repositories` replaces `whoami`. It returns the person's name and groups, and only the repositories they can read.
  - `search` returns ranked pages and sections instead of line matches. It searches every readable repository by default and matches words regardless of case or accents. Each result has a title, a short excerpt, a stable `id` and the reader URL. The output follows the shape ChatGPT's `search` expects.
  - `fetch` replaces `read_file`. It reads a document by `id`, with optional line paging, and returns its text, title, reader URL, commit and the person's role on it. The output follows the shape ChatGPT's `fetch` expects.
  - `list_skills` lists the `SKILL.md` files the person can read, which the assistant may follow when one fits the request.
  - `list_files` is kept, with `repo` optional when the person can read only one repository.
  - `explain_access` is removed. It could only explain access to paths the person can already read. The role moves into `fetch`'s metadata.
- **Ranking computed only over what the caller can read.** Word statistics, scores and excerpts come only from the caller's visible content, so ranking reveals nothing about hidden pages.
- **Helpful errors.** An unknown or missing `repo` answers with the list of repositories the person can read. Required parameters (`query`, `id`) are declared required.
- **Integrations page.** A new page at `/<workspace>/integrations` that every workspace member can open. It shows the workspace's connector URL with a copy button, plus step-by-step instructions for Claude, for ChatGPT and for any other MCP client. It is linked from the workspace menu, the reader and `/docs`.
- **Rollout.** Update the stale Clerk task in `add-mcp-connector`, then check the connector on staging with Claude and ChatGPT, as two people with different rights. *Update:* the `MCP_CONNECTOR_ENABLED` flag was removed, so the connector is on for every workspace in staging and production. The staging check still has to be done.
- **Later, not in this change:** semantic (embedding) search. It depends on choosing an embedding provider that would receive company content.

## Capabilities

### New Capabilities

- `assistant-integrations`: the web page where a workspace member finds their connector URL and how to connect Claude, ChatGPT or another MCP client.

### Modified Capabilities

- `mcp-connector`: tool set, ranked search, document fetch, server instructions, repository selection and error wording. This capability is introduced by the in-flight change `add-mcp-connector` and is not yet in `openspec/specs/`. That change must be archived first, so this delta applies to its requirements.

## Impact

- Code: `web/` only.
  - `web/lib/mcp.ts`: tool registration, descriptions, instructions, the new tools.
  - New `web/lib/search/`: tokenizer, markdown sectioning, BM25 ranking.
  - `web/lib/server/mcp.ts`: loading every readable repository for a search.
  - New `web/app/[workspace]/integrations/page.tsx` and its components.
  - Links in `web/components/workspace/workspace-menu.tsx`, the reader sidebar and `web/app/docs/page.tsx`.
  - `web/lib/workspace-paths.ts`: `integrations` becomes a reserved name under a workspace, like `settings`.
- Clients: none are connected yet (the flag is off everywhere), so renaming and removing tools breaks no one.
- Dependencies: none new. Ranking is in-process code, with no search service.
- Gateway (`server/`), CLI (`cli/`) and permission format: unchanged.
- Operations: none. The `MCP_CONNECTOR_ENABLED` flag was removed and the connector is always on. Rollback means redeploying the previous web image.
