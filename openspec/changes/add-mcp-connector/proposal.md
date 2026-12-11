# Proposal

## Why

GitFacet delivers company knowledge as plain git: each person clones a filtered view, and coding agents read it as files. People who work in chat clients such as claude.ai cannot clone, so they have no way to bring their own view of the repository into a conversation. A remote MCP connector that each person adds to Claude gives them that view without changing the git model: same `.permissions`, same filtered content, read-only.

## What Changes

- New **read-only MCP connector** served by the web control plane (`web/`), one address per workspace: `https://<web host>/<workspace>/mcp`.
- **Sign-in through OAuth**, with the existing Clerk instance as the authorization server: unauthenticated calls get `401` with a pointer to protected-resource metadata (RFC 9728), and MCP clients register themselves (Client ID Metadata Documents or dynamic client registration).
- **Five tools**: `whoami`, `list_files`, `read_file`, `search`, `explain_access`. Every answer comes from the latest `main` commit, filtered by the caller's rights in `.org/` and `.permissions`, as in a `git clone`.
- **Hidden paths answer like missing paths**, in every tool and every error.
- **Membership checked on every call**: a person removed from the workspace loses access at their next call, even with an unexpired token.
- One log line per tool call, without file contents.

Out of scope for this change: any write (push is not built yet; a later `propose_change` tool could open a pull request), history and commit messages (`recent_changes`, planned through the gateway's filtered view), reading older commits, admin tools ("who can see X"), and a "connected apps" page.

## Capabilities

### New Capabilities

- `mcp-connector`: per-workspace remote MCP server that gives a signed-in person read-only access to their filtered view of the workspace's repositories.

### Modified Capabilities

None. The gateway's `identite` capability is unchanged: the gateway keeps accepting only identity tokens, so a connector access token is refused there.

## Impact

- Code: `web/` only. New route handlers for the connector and its metadata; the Clerk middleware must let these routes through and authenticate them with bearer tokens. The workspace and repository lookup used by the reader (`web/lib/server/reader.ts`, `web/lib/reader.ts`) must accept an identity coming from a token instead of the browser session. The reader is not committed yet; this change builds on it.
- Dependencies: an MCP server library for Next.js route handlers, plus Clerk's MCP helpers.
- Operations: in the Clerk dashboard, enable the OAuth application with client registration for MCP clients, in each environment.
- Gateway (`server/`), CLI (`cli/`) and permission format: unchanged.
