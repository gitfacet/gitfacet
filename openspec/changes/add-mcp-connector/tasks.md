# Tasks

## 1. Session-free core

- [x] 1.1 Land the reader (`web/lib/reader.ts`, `web/lib/server/reader.ts` and its route) and verify `npm test` passes in `web/`
- [x] 1.2 Extract a core function taking an explicit identity, workspace slug and repository from `readerContext`, make the reader use it, and verify the reader tests and pages behave as before
- [x] 1.3 Add a membership check by user identifier (no session) and verify with a unit test: member, non-member, unknown workspace give the expected results
- [x] 1.4 Add a shared permission fixture suite run by both `web/lib/acl.ts` tests and the Rust `acl` crate tests, and verify both pass in CI

## 2. OAuth and routing

- [x] 2.1 ~~Enable OAuth applications and MCP client registration in the Clerk dashboard~~ Superseded by `switch-to-better-auth`: Better Auth is the authorization server and already allows dynamic client registration (`allowDynamicClientRegistration` in `web/lib/server/auth.ts`); nothing to configure in a dashboard
- [x] 2.2 Add the MCP and Clerk MCP helper dependencies and the `MCP_CONNECTOR_ENABLED` flag; verify the connector routes answer 404 when the flag is off
- [x] 2.3 Serve protected-resource metadata at `/.well-known/oauth-protected-resource/<workspace>/mcp` and verify its content with a route test
- [x] 2.4 Add the connector routes to the middleware exceptions and a test listing every exception; verify the test fails when an unlisted route is made public
- [x] 2.5 Implement the bearer wrapper (OAuth access tokens only, 401 with `resource_metadata`, membership check, same answer for unknown workspace) and verify the "Accepted tokens" and "Workspace membership" scenarios in route tests

## 3. Tools

- [x] 3.1 Create the stateless MCP route at `app/[workspace]/mcp/route.ts` with read-only annotations and repository selection; verify the "Repository selection" and "Read-only" scenarios
- [x] 3.2 Implement `whoami` and verify its scenario, including a person absent from `.org/users.yaml`
- [x] 3.3 Implement `list_files` and verify the listing, depth limit and hidden-entry scenarios
- [x] 3.4 Implement `read_file` with paging, the 512 KiB limit and binary detection; verify its scenarios and that hidden and missing paths give identical results
- [x] 3.5 Implement `search` with the per-call budget and the blob-SHA cache; verify the hidden-folder and truncation scenarios and that hidden blobs are never fetched
- [x] 3.6 Implement `explain_access` and verify the group-grant scenario and the "not found" answer for hidden paths
- [x] 3.7 Map source failures to "unavailable, try again" and verify no tool returns an empty view when GitHub fails
- [x] 3.8 Add the per-call log line and verify with a test that it contains no file content or snippet

## 4. Documentation and rollout

- [x] 4.1 Add a "Connect Claude" section to the workspace docs (`web/app/docs`) with the connector address and sign-in steps; verify the page renders
- [x] 4.2 Moved to `mcp-natural-language-and-integrations` (task 8.1), which reworks the tools first: ~~Connect claude.ai to staging, run each tool as two people with different rights, and verify each answer matches what `git clone` through the gateway shows them~~
- [x] 4.3 Moved to `mcp-natural-language-and-integrations` (task 8.2): ~~Enable `MCP_CONNECTOR_ENABLED` in production after the staging check and verify the metadata route answers 200~~

## Workflow follow-up

- Archive this change before `mcp-natural-language-and-integrations`, whose `mcp-connector` delta modifies the requirements added here.
