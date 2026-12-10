## Context

Batch C (`Opus-Web`) of Wave 2. References: `docs/design/saas-multitenant-blueprint.md` §4 (the plan), `docs/design/opus-work-packages.md` §5, `docs/design/wave2-reconciliation.md`, `docs/security/remediation-plan.md` batch E and §7.

## Goals / Non-Goals

**Goals:** follow plan §4 as written; logic in `web/lib/` with injected dependencies, tested without network; routes reduced to wiring.

**Non-Goals:** billing, member management (it stays in Clerk), actual creation of the GitHub App and Clerk configuration.

## Decisions

1. **Split.** `lib/` contains the pure logic (`repo-token`, `internal-api`, `github-app`, `github-state`, `github-install`, `github-sync`, `github-webhook`, `org`); `lib/server/` wires Clerk, Postgres and `fetch` (marked `server-only`). The tests use an in-memory store and a fake `fetch`.
2. **Constant cost of the internal route.** Clerk then a single SQL query are always called for a well-formed request; unknown repository, disabled repository, suspended installation and non-member give the same 403.
3. **Tokens.** In-memory cache per `(installation_id, github_repo_id)`, ignored within 10 minutes of expiry, 50 minutes at most, 1,000 entries, simultaneous requests shared. The synchronization token (`metadata: read`, whole installation) is never kept.
4. **Webhook.** Body bounded to 1 MiB (remediation plan §7.3, stricter than the plan's 5 MiB). It never links anything: it re-reads the state through `syncInstallation`, marks deleted or suspended.
5. **Permissions explorer.** Repository, branch and `contents: read` token provided by the page; model cached per commit; file preview through a server route (`/api/org/repos/[id]/raw`) so that private repositories work without sending a token to the browser.

## Deviations from the plan

| Plan item | Deviation | Reason |
|---|---|---|
| §4.5 step 1: refuse a request that carries `X-Forwarded-For` | not done | Next.js itself adds `X-Forwarded-For` to every request (`base-server`), the check would refuse everything. The plan provides for this removal if V3 is false; the shared secret remains the control |
| §4.3.7: webhook body ≤ 5 MiB | ≤ 1 MiB | requirement SEC-09 §7.3 of the remediation plan, stricter |
| remediation E6: `0002_constraints.sql` file | constraints placed in `0002_github_installations.sql` | a single 0002 file, as required by the plan and the reconciliation |
| §4.3.5: `gf_claim` cookie | also contains the account names and the installer's GitHub identity (signed, no token) | the choice page must display the accounts, and the installation row keeps who installed it |

## Risks / Trade-offs

- The content policy depends on the Clerk public key provided at build time; a custom domain not provided at build time would block Clerk.
- Points V1 to V3 of plan §6 remain to be checked on the real staging GitHub App.
