# Migrate the GitHub App control plane to Rust

## Why

After Phase 1 removes repository content, ACL, commit and bootstrap GitHub calls from `web/`,
the Next.js service still holds GitHub App credentials, mints installation tokens and supplies
those tokens to the gateway through `/api/internal/repo-token`. This keeps public web ingress in
the repository-data trust boundary and leaves SEC-07 §3 unresolved.

## What changes

- Set the author and committer of the commits that web requests from the authenticated caller, and
  record each of these writes in the gateway's audit event.
- Make the formally verified Rust `server/` binary the sole holder of GitHub App keys and the
  sole caller of `api.github.com` for repository data.
- Add RS256 App JWT and single-repository installation-token minting to
  `server/modules/upstream-github`, with an in-memory cache, a five-minute expiry margin and
  `purge_gen` generation tags from the M5a purge path.
- Replace token delivery with HMAC-signed metadata-only `/api/internal/repo-access` responses
  from the web Postgres/Better Auth control plane.
- Cut over staging and production through an eight-step, dual-provisioned Railway sequence,
  including managed storage, backup, installation sync, detach and webhook invalidation.
- Remove all GitHub App and storage-App private keys from web, delete the old token route and
  enforce zero `api.github.com` calls in `web/`.

## Capabilities

### Modified capabilities

- `rust-control-plane` — the SaaS resolver obtains authorization metadata from web and mints
  scoped GitHub access locally in Rust.
- `managed-github-storage` — storage provisioning and backup GitHub operations run behind Rust
  internal endpoints.

### Removed capabilities

- `web-github-token-delivery` — web no longer returns installation tokens through
  `/api/internal/repo-token`.

## Impact

The gateway receives GitHub App credentials through Railway `gateway_secret_variables` in
`infra/envs/staging/main.tf` and `infra/envs/prod/main.tf`, while web retains only Postgres,
Better Auth and metadata authorization responsibilities. Rust becomes responsible for JWTs,
installation tokens, managed storage, backups, installation lifecycle and invalidation. The
cutover retains the old route until observed idle, then removes it and the corresponding web
credential maps.

## Out of scope

- Changing Better Auth identity, organization membership or Postgres authorization semantics.
- Changing GitHub App permissions beyond the minimum metadata and repository-scoped contents
  permissions required by the existing flows.
- Moving unrelated OAuth sign-in or public UI behavior into Rust.
- Treating tests or lint as the only enforcement. Deployment credential inventory and web egress
  policy are part of the acceptance boundary.
