# Design

## Decisions

Option A keeps the App at `contents: write` and `metadata: read`. Repository creation happens in GitHub's own UI, so onboarding does not require the broader and rejected Option B `administration: write` permission.

Canonical directories use `.org/identities.yaml` (`version: 3`, `identities:` map). Inspection also recognizes legacy `.org/users.yaml` (`version: 2`, `users:` map) and marks repositories with both files present simultaneously as `invalid_directory`, matching `server/crates/acl`.

Validation matches `server/crates/acl/src/parse.rs`: unknown fields are rejected, entry names follow `^[a-z0-9][a-z0-9._-]*$` (max 64 characters, `agent-` reserved exclusively for `type: service`), service accounts require `sub` with no `email` or `admin: true`, `owner` references a user entry, `(iss, sub)` pairs and lowercased `email` values are unique, `sub` has no control characters and max 255 chars, and caller matching respects normalized `iss`. Before direct bootstrap on a repository without an existing directory, all existing `.permissions` (root and nested) and `.org/groups/*.ya?ml` files at the inspected `sha` are validated against `server/crates/acl/src/parse.rs` rules; any schema errors or references to named principals (independent of the requested `username`, preventing principal hijacking and username-existence probing) fail closed as `invalid_directory` (`422`).

All generated YAML is built with the `yaml` AST (`identities:` v3 + `.permissions` v2) and self-validated before any preview or commit. Untrusted identity values become scalar nodes and cannot inject keys or structure.

Per ADR-001 and ADR-013, workspace roles (`org:admin`) never grant read or write access to an existing repository directory. Direct bootstrap commits are allowed strictly when no directory exists (`empty_repo` or `needs_bootstrap`). When an existing directory is present and excludes the caller (`needs_member`) or is malformed (`invalid_directory`), GET hides directory contents, `.permissions` existence, `directoryPath`, and existing member names (no username-existence oracle), POST refuses with `403 forbidden` or `422 invalid_directory`, and the UI offers only a caller-scoped agent prompt.

Non-empty repositories with no directory use one Git Data API commit and compare-and-swap branch movement. Repositories with zero commits use sequential Contents API writes. A protected branch or denied write never causes a blind overwrite; the UI highlights the exact agent prompt instead.

Mutations require an exact origin, a current session, a re-verified Clerk organization administrator, ownership of an enabled workspace repository (`repo.enabled`; disabled repositories answer `404 not_found`), explicit confirmation, and installation contents-write access. Tokens remain in memory and error messages never expose token values.
