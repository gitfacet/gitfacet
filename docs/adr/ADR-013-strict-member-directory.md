# ADR-013: Strict member directory

## Decision

`.org/users.yaml` is the single source of truth and a closed allowlist for repository membership. An authenticated OIDC user absent from the file receives HTTP 403, including when the root `.permissions` grants `@all`. The `@all` subject covers every user listed in `.org/users.yaml`.

Only users with `admin: true` may edit `.org/users.yaml` and `.org/groups/*.yaml`.

`ORG_DOMAIN` and `OIDC_ORG_ID` are optional defense-in-depth identity-provider filters in `identity-oidc`. When configured they continue to enforce verified email domain, Google `hd`, or `org_id` claims. When omitted, verified OIDC identities are still restricted by the directory.

This updates SEC-02 and supersedes the mandatory startup restriction described by ADR-009, ADR-011, and ADR-012.
