# web/ — GitFacet control plane

Next.js application linking a **Clerk organization** to **GitHub repositories** via the public `GitFacet` GitHub App, and issuing repository-scoped access tokens to the SaaS gateway.

## What the application does

1. **Workspace dashboard** (`/<workspace>`): repositories of the active Clerk organization, grouped by GitHub installation. An administrator connects repositories, syncs, enables or disables a repository, or detaches an installation. A member sees the list and commands.
2. **Replica page** (`/<workspace>/gh/<owner>/<repo>`, named `<workspace>/gh/<owner>/<repo>`; the old `/repos/<owner>/<repo>` redirects there). Signed-out visitors to `/` land on the public home page `/home`; signed-in users go to their workspace at `/<workspace>`. The page shows the two commands to copy (`gfct auth login --url …`, then `git clone …`) and the permissions explorer. The clone URL names the replica too: `<gateway>/<workspace>/gh/<owner>/<repo>.git`; the gateway still accepts the older `<gateway>/<owner>/<repo>.git`.
3. **Internal API** (`POST /api/internal/repo-token`): the gateway asks "can this user read this repository, and with which token?". It sends `workspace` (the slug from the clone URL) when the URL names one, and the lookup is then limited to that workspace. Constant-time response, identical refusal for all negative cases.
4. **Health** (`GET /api/health`): 200 if Postgres responds, otherwise 503.

The web repository URL can also be used directly with `git clone`. Its initial `GET …/info/refs` receives a 308 to `GITACL_PUBLIC_URL`, preserving Git's service query. The web origin is public only for this validated redirect and never receives the authenticated packfile requests. `gfct auth login` should use the gateway URL shown by the page, because the CLI stores credentials per origin. The shorter `/<workspace>/<repo>` form is intentionally not supported because it omits the GitHub owner and overlaps the web app's workspace/repository route.

## Commands

| Command | Role |
|---|---|
| `npm test` | unit and API tests, offline (mocked Clerk, GitHub, Postgres) |
| `npm run typecheck` | TypeScript type checking |
| `npm run migrate` | apply Postgres migrations (`DATABASE_URL` required) |
| `bash scripts/ci.sh` | full CI pipeline: install, test, typecheck, build |
| `bash scripts/test-migrations.sh` | migrations against a disposable Postgres in Docker |
| `docker build -t gitfacet-web --build-arg NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY=pk_... .` | production image |

## Environment variables

| Variable | Required | Role |
|---|---|---|
| `DATABASE_URL` | yes | Postgres. Railway private address: nothing to add; public address: `?sslmode=require` |
| `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` | yes, **at build time** | Clerk publishable key, baked into the browser bundle and Content-Security-Policy |
| `CLERK_SECRET_KEY` | yes | Clerk secret key |
| `NEXT_PUBLIC_CLERK_SIGN_IN_URL`, `NEXT_PUBLIC_CLERK_SIGN_UP_URL` | no | `/sign-in`, `/sign-up` |
| `INTERNAL_API_SECRET` | yes | shared secret with the gateway, at least 32 characters. Shorter: the internal route always returns 401 |
| `INTERNAL_API_SECRET_PREVIOUS` | no | previous secret, accepted during rotation |
| `APP_URL` | yes | public origin of `web` (`https://gitfacet.com`); every mutation must come from this origin |
| `GITACL_PUBLIC_URL` | yes | public origin of the gateway (`https://git.gitfacet.com`), used in displayed commands |
| `GITHUB_APP_ID`, `GITHUB_APP_SLUG` | yes | ID and slug of the GitHub App |
| `GITHUB_APP_CLIENT_ID`, `GITHUB_APP_CLIENT_SECRET` | yes | OAuth code exchange on installation callback |
| `GITHUB_APP_PRIVATE_KEY` | yes | App private key: PEM, single-line PEM with `\n`, or base64-encoded PEM |
| `GITHUB_WEBHOOK_SECRET` | yes | webhook signature secret (without it: 503) |
| `GITHUB_STATE_SECRET` | yes | signing key for installation `state` and chooser cookie, at least 32 bytes |
| `GITHUB_API_URL`, `GITHUB_WEB_URL` | no | defaults `https://api.github.com`, `https://github.com` |
| `GITFACET_MIGRATE_ON_START` | no | `1` by default; `0` skips migrations on container startup |
| `MCP_CONNECTOR_ENABLED` | no | Set to `1` or `true` to expose the read-only MCP connector and OAuth metadata routes. Unset or any other value keeps them at 404. |
| `CLERK_ISSUER` | no | Clerk OAuth issuer used in protected-resource metadata. If unset, the configured Clerk frontend API value is used. |

A missing required variable stops the affected route with 503 and an error line naming the variable, never its value.

## GitHub App settings

Two apps: `GitFacet` (production, `https://gitfacet.com`) and `GitFacet Staging` (staging, `https://staging.gitfacet.com`), because an app only has one webhook URL.

| Setting | Value |
|---|---|
| Visibility | public |
| Repository permissions | `Contents`: read & write; `Metadata`: read |
| Events | `Installation target`, `Repository` (`installation` and `installation_repositories` are always sent) |
| "Request user authorization (OAuth) during installation" | enabled |
| Callback URL | `https://gitfacet.com/api/github/callback` |
| Webhook URL | `https://gitfacet.com/api/github/webhook`, with secret `GITHUB_WEBHOOK_SECRET` |
| User token expiration | enabled |

The reference manifest is `infra/github-app/manifest.json`.

## Clerk settings

- Organizations enabled; `org:admin` connects repositories, every member sees them.
- The ID token used by `gfct` carries `sub = user_...`: this is the identifier the gateway sends in `user_id`.
- Custom Frontend API domain (production): build the image with the production publishable key so CSP allows it.

### MCP connector OAuth application

In the Clerk Dashboard, create or enable the OAuth application for the web environment. Enable Client ID Metadata Documents and Dynamic Client Registration so MCP clients such as Claude can register themselves. Set the application consent name to GitFacet and add the connector origin and callback URLs requested by the client. Repeat this in staging and production. Set `MCP_CONNECTOR_ENABLED=1` only after the application is configured. The protected-resource metadata endpoint is `/.well-known/oauth-protected-resource/<workspace>/mcp` and advertises this Clerk issuer.

## Security

- All pages and routes go through Clerk and require a session, except sign-in and sign-up. Excluded from Clerk, each with its own auth: `/api/internal/*` (shared secret), `/api/github/webhook` (signature), `/api/health` (public), `/.well-known/oauth-protected-resource/<workspace>/mcp` (public OAuth metadata, gated by `MCP_CONNECTOR_ENABLED`), `/<workspace>/mcp` (Clerk OAuth bearer token, gated by `MCP_CONNECTOR_ENABLED`).
- Headers on all responses: `Strict-Transport-Security`, Clerk-compatible Content-Security-Policy, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Permissions-Policy`.
- Installation: signed `state` (HMAC) bound to the user and a cookie, proof that the installation belongs to the user's GitHub installations, proof of GitHub account admin, Clerk role re-verified. A webhook never binds anything.
- Installation tokens: scoped to a single repository, kept in RAM only (50 minutes max), never stored in DB, on disk, or in logs.

## Checks to verify on the real GitHub App (plan §6)

| # | Assumed fact | If false |
|---|---|---|
| V1 | `GET /user/memberships/orgs/<login>` responds with the app's user token | add the `Members: read` organization permission, no code change needed |
| V2 | With OAuth during installation, GitHub returns `code`, `state`, and `installation_id` | the chooser flow (`/connect/choose`) covers the fallback |
| V3 | Railway's public ingress adds `X-Forwarded-For`, private networking never does | N/A here: Next.js itself adds this header on every request, so the check is omitted; the shared secret is the control |
