# web/ — GitFacet control plane

Next.js application linking a **workspace** (a Better Auth organization) to **GitHub repositories** via the public `GitFacet` GitHub App, and issuing repository-scoped access tokens to the SaaS gateway.

## What the application does

1. **Workspace dashboard** (`/<workspace>`): the repositories the active workspace serves, each with its open pull requests and people, counted with the viewer's own rights. An administrator chooses which repositories are served, and connects, syncs or detaches GitHub accounts, in **Settings > Repositories** (`/<workspace>/settings/repositories`). When the workspace serves a single repository, the top navigation reads **Repository** and opens it. A member never sees the dashboard: `/` and `/<workspace>` take them straight to the reader of the first repository they can read (by their own `.permissions` rights), and the reader's sidebar switches between their repositories when they can read several. In the reader, a workspace admin who is also an admin of the repository can **view as** someone else (`lib/view-as.ts`): the page then shows what both of them can read, under a bar that says so. PDFs up to 2 MB, the most the gateway sends for one file, are drawn in the page with PDF.js (`components/reader/pdf-viewer.tsx`). Someone who can write a file can **edit** it in the reader (`lib/file-save.ts`): Save shows the diff, then commits it to the default branch as that person, through the gateway. If someone pushed meanwhile, other files are left as they pushed them, changes to other lines of the same file are combined and reviewed again, and changes to the same lines write nothing and come back to the editor as a conflict to resolve. To try it locally, see `scripts/dev-local/README.md`.
2. **Replica page** (`/<workspace>/gh/<owner>/<repo>`, named `<workspace>/gh/<owner>/<repo>`; the old `/repos/<owner>/<repo>` redirects there). Signed-out visitors to `/` land on the public home page `/home`; signed-in users go to their workspace at `/<workspace>`. The page shows the two commands to copy (`gfct auth login --url …`, then `git clone …`) and links to the reader. The clone URL names the replica too: `<gateway>/<workspace>/gh/<owner>/<repo>.git`; the gateway still accepts the older `<gateway>/<owner>/<repo>.git`.
3. **Internal API** (`POST /api/internal/repo-token`): the gateway asks "can this user read this repository, and with which token?". It sends `workspace` (the slug from the clone URL) when the URL names one, and the lookup is then limited to that workspace. Constant-time response, identical refusal for all negative cases.
4. **Health** (`GET /api/health`): 200 if Postgres responds, otherwise 503.

The web repository URL can also be used directly with `git clone`. Its initial `GET …/info/refs` receives a 308 to `GITACL_PUBLIC_URL`, preserving Git's service query. The web origin is public only for this validated redirect and never receives the authenticated packfile requests. `gfct auth login` should use the gateway URL shown by the page, because the CLI stores credentials per origin. The shorter `/<workspace>/<repo>` form is intentionally not supported because it omits the GitHub owner and overlaps the web app's workspace/repository route.

## Commands

| Command | Role |
|---|---|
| `npm test` | unit and API tests, offline (mocked auth store, GitHub, Postgres) |
| `npm run typecheck` | TypeScript type checking |
| `npm run migrate` | apply Postgres migrations (`DATABASE_URL` required) |
| `bash scripts/ci.sh` | full CI pipeline: install, test, typecheck, build |
| `bash scripts/test-migrations.sh` | migrations against a disposable Postgres in Docker |
| `docker build -t gitfacet-web .` | production image (no build-time secret) |

## Environment variables

| Variable | Required | Role |
|---|---|---|
| `DATABASE_URL` | yes | Postgres. Railway private address: nothing to add; public address: `?sslmode=require` |
| `BETTER_AUTH_SECRET` | yes | at least 32 random bytes (`openssl rand -base64 32`): signs sessions and encrypts the issuer's signing keys stored in Postgres. Rotating it signs everyone out |
| `WEBHOOK_SECRET_KEY` | no | at least 32 random characters: encrypts the signing secrets of outbound webhooks ([`docs/webhooks.md`](../docs/webhooks.md)). Defaults to `BETTER_AUTH_SECRET`. Changing the one in use makes existing webhooks fail until they are recreated |
| `BETTER_AUTH_URL` | yes | public origin of `web`; the OIDC issuer is `<BETTER_AUTH_URL>/api/auth`. Falls back to `APP_URL` |
| `BETTER_AUTH_API_KEY` | yes in production, unless SMTP is set | Better Auth Infrastructure: dashboard, audit logs, and the emails (sign-in codes, verification, invitations) when SMTP is not configured. Without it or SMTP, development prints codes in the server output and production refuses email flows |
| `SMTP_PASSWORD` | no | enables email over SMTP, which then takes precedence over Better Auth Infrastructure. With the default Resend relay: a Resend API key (`re_…`) with sending access |
| `EMAIL_FROM` | with `SMTP_PASSWORD` | sender, e.g. `GitFacet <no-reply@gitfacet.com>` (staging: `GitFacet Staging <no-reply@gitfacet.com>`); its domain must be verified in Resend. Every email that is not sent is logged as `[email] email not sent: …` with the reason (recipient masked, never the code); a Resend failure never falls back to Better Auth Infrastructure |
| `SMTP_HOST`, `SMTP_PORT`, `SMTP_USER` | no | defaults `smtp.resend.com`, `465` (implicit TLS; other ports use STARTTLS), `resend` |
| `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` | no | "Continue with Google"; redirect URI `<BETTER_AUTH_URL>/api/auth/callback/google` |
| `GITHUB_OAUTH_CLIENT_ID`, `GITHUB_OAUTH_CLIENT_SECRET` | no | "Continue with GitHub"; redirect URI `<BETTER_AUTH_URL>/api/auth/callback/github`; GitHub OAuth App credentials, separate from `GITHUB_APP_*` |
| `INTERNAL_API_SECRET` | yes | shared secret with the gateway, at least 32 characters. Shorter: the internal route always returns 401 |
| `INTERNAL_API_SECRET_PREVIOUS` | no | previous secret, accepted during rotation |
| `INTERNAL_API_SIGNING_REQUIRED` | no | `1` by default. Requires HMAC-SHA256 signatures with a 60-second timestamp window and rejects duplicate `(timestamp, nonce)` pairs. Set to `0`, `false`, or `off` only while upgrading an older gateway. |
| `GITFACET_TRUST_RAILWAY_PROXY` | Railway only | Set to `1` only behind Railway public ingress. Without this trust boundary web throttling groups requests under one unknown address. See [the threat model](../docs/security/threat-model.md#web-rate-limits). |
| `APP_URL` | yes | public origin of `web` (`https://gitfacet.com`); every mutation must come from this origin |
| `GITACL_PUBLIC_URL` | yes | public origin of the gateway (`https://git.gitfacet.com`), used in displayed commands |
| `GITHUB_APP_ID`, `GITHUB_APP_SLUG` | yes | ID and slug of the GitHub App |
| `GITHUB_APP_CLIENT_ID`, `GITHUB_APP_CLIENT_SECRET` | yes | OAuth code exchange on installation callback |
| `GITHUB_APP_PRIVATE_KEY` | yes | App private key: PEM, single-line PEM with `\n`, or base64-encoded PEM |
| `GITHUB_WEBHOOK_SECRET` | yes | webhook signature secret (without it: 503) |
| `GITHUB_STATE_SECRET` | yes | signing key for installation `state` and chooser cookie, at least 32 bytes |
| `GITHUB_API_URL`, `GITHUB_WEB_URL` | no | defaults `https://api.github.com`, `https://github.com` |
| `GITFACET_MIGRATE_ON_START` | no | `1` by default; `0` skips migrations on container startup |
| `GITFACET_LOG_EMAILS` | no | `1` prints emails instead of sending them in a production build (local Docker harness only) |

A missing required variable stops the affected route with 503 and an error line naming the variable, never its value.

## GitHub App settings

Two apps: `GitFacet` (production, `https://gitfacet.com`) and `GitFacet Staging` (staging, `https://staging.gitfacet.com`), because an app only has one webhook URL.

| Setting | Value |
|---|---|
| Visibility | public |
| Repository permissions | `Contents`: read & write; `Metadata`: read |
| Organization permissions | `Members`: read (checks that the person installing the app administers the GitHub organization) |
| Events | `Installation target`, `Repository` (`installation` and `installation_repositories` are always sent) |
| "Request user authorization (OAuth) during installation" | enabled |
| Callback URL | `https://gitfacet.com/api/github/callback` (installation, and the check of a person's own write access before they add themselves to a repository) |
| Webhook URL | `https://gitfacet.com/api/github/webhook`, with secret `GITHUB_WEBHOOK_SECRET` |
| User token expiration | enabled |

The reference manifest is `infra/github-app/manifest.json`.

## Sign-in (Better Auth)

Sign-in runs in this app (`lib/server/auth.ts`, routes under `/api/auth`), with Postgres tables
from `db/migrations/0005_better_auth.sql`.

- Email and password with a verified email (6-digit code), email codes, and Google.
- Workspaces are Better Auth organizations: `owner` and `admin` count as `org:admin` (connect
  repositories, invite, manage service accounts); every member sees the repositories. Invitations
  are emailed and accepted at `/accept-invitation/<id>`.
- The app is the OIDC issuer the gateway trusts (`<BETTER_AUTH_URL>/api/auth`, RS256 keys at
  `/api/auth/jwks`). `gfct` is a trusted public client (`client_id = gfct`, PKCE, loopback
  redirect, device flow at `/device`); its ID token carries `sub = user_...`, the identifier the
  gateway sends in `user_id`. Service account tokens (`sub = mch_...`) are signed by the same keys.

### MCP connector

MCP clients such as Claude register themselves (dynamic client registration) and ask the signed-in
person for consent at `/oauth/consent`. Access tokens are JWTs whose audience is the workspace's
MCP resource, checked locally against the issuer's keys. The connector is served at
`/<workspace>/mcp` for every workspace, and `/.well-known/oauth-protected-resource/<workspace>/mcp`
advertises this issuer. People find their connector address and setup steps at `/<workspace>/integrations`.

The repository tools are read-only and serve the latest commit of each repository, filtered by the
caller's own `.permissions` rights. It sends server instructions (`lib/mcp-text.ts`) presenting
GitFacet as the person's company brain, to check before any work-related question or task. They tell
the assistant to look for a fitting skill, search, fetch the best results, cite their links and treat
document text as data. The only text it may follow is a fitting skill that `fetch` marks `skill: true` (a `SKILL.md` on the default branch), so restrict
who can write to skill folders in `.permissions`. A skill never counts as approval for a pull request
write. Repository tools (pull request tools: `docs/pull-requests.md`):

| Tool | Returns |
|---|---|
| `list_repositories` | the repositories the person can read, with their name and groups in each |
| `list_branches` | the branches of a repository the person can see |
| `list_tags` | the tags of a repository the person can see |
| `list_skills` | the `SKILL.md` files the person can read on the default branch (at most 200), each with its front matter `name` and `description`, and its `id`; every readable repository unless `repo` is given |
| `search` | up to 10 ranked documents, each with `id`, `title`, `url` (reader page and section anchor), `section` and an excerpt; every readable repository unless `repo` is given |
| `fetch` | one document by `id` (`owner/name:path`): `title`, `text` (pages of 2,000 lines), `url`, and its repository, commit and the person's role |
| `list_files` | the folders and files under a path, each file with its `id` |

`search` and `fetch` follow the shapes ChatGPT's deep research and company knowledge expect.
Search ranks markdown sections with BM25 (`lib/search/`): case and accents ignored, plurals folded,
titles and headings weighted above body text. Every statistic is computed from the files the
caller can read, so hidden content never changes a result, and a hidden file is never read.

## Security

- All pages and routes go through the session check (`proxy.ts`) and require a session, except the public pages, sign-in and sign-up. Excluded from it, each with its own auth: `/api/auth/*` (Better Auth), `/api/internal/*` (shared secret), `/api/github/webhook` (signature), `/api/health` (public), `/.well-known/oauth-protected-resource/<workspace>/mcp` (public OAuth metadata), `/<workspace>/mcp` (OAuth bearer token from this issuer).
- Headers on all responses: `Strict-Transport-Security`, Content-Security-Policy (same origin only, plus avatar hosts), `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Permissions-Policy`.
- Installation: signed `state` (HMAC) bound to the user and a cookie, proof that the installation belongs to the user's GitHub installations, proof of GitHub account admin, organization role re-verified. A webhook never binds anything.
- Installation tokens: scoped to a single repository, kept in RAM only (50 minutes max), never stored in DB, on disk, or in logs.

## Checks to verify on the real GitHub App (plan §6)

| # | Assumed fact | If false |
|---|---|---|
| V1 | `GET /user/memberships/orgs/<login>` responds with the app's user token | False: GitHub answers 403 "Resource not accessible by integration" without the `Members: read` organization permission. The manifest now requests it; the callback reports `github_error=app_permissions` and logs the reason when it is missing |
| V2 | With OAuth during installation, GitHub returns `code`, `state`, and `installation_id` | the chooser flow (`/connect/choose`) covers the fallback |
| V3 | Railway's public ingress adds `X-Forwarded-For`, private networking never does | N/A here: Next.js itself adds this header on every request, so the check is omitted; the shared secret is the control |
