## Why

The GitFacet SaaS serves several organizations from the same gateway. It needs a **control plane** that knows, for each request, which GitHub repository belongs to which Clerk organization, whether the user is a member, and with which token to read and write that repository. Until now `web/` read a hard-coded demo repository, issued a Git token from a page (`/git-token`) and relied on Neon. The master plan (`docs/design/saas-multitenant-blueprint.md`, §4) and the remediation plan (`docs/security/remediation-plan.md`, batch E and §7) set the target.

## What Changes

- **Railway Postgres through `pg`** instead of `@neondatabase/serverless`; migration runner `web/db/migrate.mjs` with a session lock and SHA-256 digests; migration `0002_github_installations.sql` (installations, webhook deliveries, `workspace_repos` columns, constraints SEC-24.3 and SEC-24.4).
- **Public GitHub App `GitFacet`**: installation with a signed `state`, access proof (`GET /user/installations`), proof of administration of the GitHub account, Clerk role re-checked; linking by choice when GitHub does not return an `installation_id`; synchronization from GitHub; signed webhook, with anti-replay.
- **Installation tokens limited to a single repository** (`contents: write`, `metadata: read`), in memory only, 50 minutes at most.
- **Internal interface I4** `POST /api/internal/repo-token`: `branch` and `expires_at` fields, `refresh` input, constant-cost answer, secret compared by digests (rotation through `INTERNAL_API_SECRET_PREVIOUS`), JSON body of 4 KiB at most. **`GET /api/health`**.
- **Interface**: dashboard per Clerk organization, repository page with the `gfct auth login` and `git clone` commands, account choice page. **`/git-token` removed** (replaced by `gfct`).
- **Hardening**: Clerk required everywhere by default, security headers, real `cn()`, standalone non-root Docker image, `web/vercel.json` removed.

## Capabilities

### New Capabilities

- `plan-de-controle-web`: linking GitHub repositories to Clerk organizations and issuing tokens to the SaaS gateway.

### Modified Capabilities

None.

## Impact

- Code: `web/` only.
- SaaS gateway (batch B): consumes interface I4 and `/api/health`; format unchanged compared to the plan.
- Operations: new environment variables (see `web/README.md`), one GitHub App per environment.
