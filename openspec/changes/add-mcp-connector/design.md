# Design

## Context

See proposal.md for motivation. Relevant current state:

- `web/` is a Next.js app behind `clerkMiddleware` (`web/proxy.ts`), which fails closed: every route needs a Clerk session except a public allow-list and a few routes with their own authentication (`api/internal`, `api/github/webhook`, `api/health`).
- The reader (`web/lib/server/reader.ts`, `web/lib/reader.ts`, not committed yet) already does what the connector needs for one request: resolve the workspace and the linked repository, get a GitHub installation token, load `.org/` and `.permissions` at head `H` (`loadRepo`), map the signed-in person to a directory name (`directoryName`), and build the visible tree (`visibleTree`, `canReadFile`). It takes the identity from the browser session (`currentIdentity()`, `workspaceAccess(slug)`).
- Rights are resolved in TypeScript by `web/lib/acl.ts`, a port of the Rust `resolution-droits` logic used by the gateway.
- The gateway (`identite` capability) accepts only OIDC identity tokens, valid up to 24 h and non-revocable. That rule stays as it is.

## Goals / Non-Goals

**Goals:**
- Reuse the reader's path from workspace to visible tree, with the identity coming from an OAuth token instead of a session.
- Keep the connector stateless so it scales like the rest of `web/` on Railway.
- Fail closed: any error in token checks, membership or repository loading returns no data.

**Non-Goals:**
- A second permission engine: the connector uses `web/lib/acl.ts` as the reader does.
- Filtered history. It would need the gateway's josh view and comes in a later change.
- A "connected apps" page. Revocation in v1 comes from workspace membership (checked per call) and from Clerk.

## Decisions

### 1. Host the connector in `web/`, not in the gateway or the CLI
`web/` already has Clerk, the workspace-to-repository mapping, installation tokens and the reader. The gateway would give the josh view (history included) for free, but it has no HTTP application stack for MCP or OAuth, and no Clerk organization lookup. A local `gfct mcp` server would add nothing over the clone that coding agents already read, and it cannot be used from claude.ai.
*Alternatives:* gateway (later, for history); local stdio server in `gfct` (rejected).

### 2. One route per workspace, workspace taken from the URL
Route handler at `app/[workspace]/mcp/route.ts`. Clerk OAuth access tokens identify a user, not an active organization, so the workspace comes from the path. Membership is checked on every request against Clerk (`listUserOrgIds` or an equivalent membership lookup), which gives offboarding at the next call instead of at token expiry.
*Alternative:* one `/mcp` address with a workspace argument on every tool (rejected in exploration: more surface for cross-tenant mistakes, and it does not fit admin-added connectors in Claude Team/Enterprise).

### 3. Clerk as the OAuth authorization server
Enable Clerk's OAuth application support with client registration for MCP clients (Client ID Metadata Documents, plus dynamic client registration for clients that only support that). Verify bearer tokens in the route with Clerk's server helpers, accepting only the `oauth_token` token type. Serve protected-resource metadata at `/.well-known/oauth-protected-resource/<workspace>/mcp` (RFC 9728 path form), and authorization-server metadata through Clerk's helpers where clients need it on the resource origin.
*Alternative:* our own OAuth server or proxy (rejected: more code to secure, and Clerk already holds the users).

### 4. Middleware: let connector routes through, authenticate in the route
Add the connector route and its metadata routes to the middleware's exception list, like `api/internal`, and do bearer authentication in one wrapper shared by every connector handler. The wrapper rejects before any repository work. A unit test lists the middleware exceptions so a new public route cannot appear silently.

### 5. Split the reader into a session-free core
Extract a core function taking `(identity: { userId, emails }, workspaceSlug, repo)` and returning the same context as `readerContext`. The reader calls it with the session identity; the connector calls it with the token's user, whose verified emails come from Clerk. Both then share `loadRepo`, `directoryName`, `visibleTree` and `canReadFile`, so a reader page and a connector call cannot disagree.

### 6. Stateless Streamable HTTP
Use an MCP server library for Next.js route handlers in stateless mode: no MCP session store, every request re-checks the token and membership and re-reads `H`. Tool handlers are small functions over the core context, each unit-tested with an in-memory repository model.

### 7. Search over visible blobs with a content cache
`search` walks the visible tree at `H`, skips binary and files over 512 KiB, fetches blob contents from GitHub and greps them. Contents are cached in memory by blob SHA (bounded LRU). Sharing the cache between users is safe: a blob SHA always names the same content, and the visibility check on paths at `H` runs before any lookup. Hidden files are never fetched, so timing depends only on visible content. A per-call budget (files and bytes) bounds cost; when it is hit, the answer says results are truncated.

### 8. Errors
Tool errors are MCP tool results with `isError: true` and fixed messages: "not found", "repository not found", "no access", "unavailable, try again". Protocol-level failures (bad or missing token) are HTTP 401; membership failures use the same answer as an unknown workspace.

## Risks / Trade-offs

- [TypeScript and Rust permission logic drift, so the connector shows something the gateway would hide] → run the same permission fixtures through `web/lib/acl.ts` and the Rust `acl` crate, and fail CI on any difference.
- [Anyone can register an OAuth client] → registration alone grants nothing: the person must sign in, consent, and be a workspace member, and rights still come from `.permissions`.
- [A connector token leaks from the MCP client's side] → short access tokens and refresh revocable in Clerk; the token is refused by the gateway and gives read-only access.
- [Prompt injection: repository content written by colleagues steers the model] → read-only tools limit damage; the tool descriptions say file content is data, not instructions.
- [GitHub rate limits on installation tokens under search load] → blob cache by SHA, per-call budget, tree reads once per call.
- [The reader is not committed yet] → land the reader first; task group 1 depends on it.

## Migration Plan

1. Land the reader, then the session-free core (no behavior change for the reader).
2. Enable OAuth applications and client registration in the Clerk dashboard, in staging first.
3. Ship the connector behind `MCP_CONNECTOR_ENABLED`; when it is off, connector and metadata routes answer 404. *Update:* the flag was later removed and the connector is always on (see `mcp-natural-language-and-integrations`).
4. Test end to end from claude.ai against staging, then enable in production.

Rollback: redeploy the previous web image (the `MCP_CONNECTOR_ENABLED` switch no longer exists). Nothing else depends on the connector.

## Open Questions

- Whether Clerk access tokens carry an audience bound to the connector address (RFC 8707). If they do, also check `aud` in the wrapper; the spec holds either way, since only tokens of the GitFacet OAuth application are accepted.
- Access-token lifetime to configure in Clerk (target: 15 minutes or less).
