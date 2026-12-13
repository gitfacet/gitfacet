# Design

## Decisions

Option A keeps the App at `contents: write` and `metadata: read`. Repository creation happens in GitHub's own UI, so onboarding does not require the broader and rejected Option B `administration: write` permission.

Directory usernames follow the gateway and `server/crates/acl` identity grammar, are at most 64 characters, reserve `agent-`, and receive numeric suffixes on collision. Repository names use GitHub's safe 100-character grammar.

All generated YAML is built with the `yaml` AST. Untrusted identity values therefore become scalar nodes and cannot inject keys or structure. Existing documents are edited in place so comments and unrelated entries survive.

Non-empty repositories use one Git Data API commit and compare-and-swap branch movement. Repositories with zero commits use sequential Contents API writes. A protected branch or denied write never causes a blind overwrite. The UI offers the exact agent prompt instead.

Mutations require an exact origin, a current session, a re-verified Clerk organization administrator, ownership of the workspace repository, an explicit confirmation, and installation contents-write access. Tokens remain in memory and error messages never expose token values.
