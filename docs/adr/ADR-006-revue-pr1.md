# ADR-006 — Follow-up of the PR #1 review: the 8 points of "open decisions"

**Status:** accepted, December 9, 2026; points 5 and 6 still open. Closes [`docs/archive/decisions-a-trancher.md`](../archive/decisions-a-trancher.md).

## Context

The PR #1 review (`d4a3976`) had listed 8 decisions to make before implementation. This record gives, for each one, what was decided and where it is written.

## Decision, point by point

| No. | Topic | Decision | Where |
|---|---|---|---|
| 1 | Keep `files:` from the MVP on | **Option A**: folder granularity only; `files:` refused at push time (`format` code), read for compatibility | [ADR-001](ADR-001-modele-acl.md), [`format-permissions`](../../openspec/specs/format-permissions/spec.md) |
| 2 | `push_mode: pr` in Phase 1 | **Refused** at push time (`format` code), never silently ignored again | [ADR-001](ADR-001-modele-acl.md) |
| 3 | `inherit: false` and `history_on_grant` | **`history_on_grant` removed**: history is always cut at the date of the grant; the key is refused at push time | [ADR-001](ADR-001-modele-acl.md), [`vue-filtree`](../../openspec/specs/vue-filtree/spec.md) |
| 4 | "Super-admins only" folder | **Option A**: a folder with `inherit: false` and no local admin is accepted as long as `.org/admins.yaml` is not empty (example `juridique/`) | [ADR-001](ADR-001-modele-acl.md), [`format-permissions`](../../openspec/specs/format-permissions/spec.md) |
| 5 | Identity format (identifier or email) | **Open.** In the meantime: single-domain identifier `^[a-z0-9][a-z0-9._-]*$`, part of the email before `@` of the `ORG_DOMAIN` domain. External people and multi-domain will require a new version of the format | [ADR-005](ADR-005-authentification-duale.md), [`identite`](../../openspec/specs/identite/spec.md) |
| 6 | Web interface: one container or two services | **Open**, tracked in issue #11. No web interface is in the MVP; sign-in goes through the `gfct` CLI | [ADR-005](ADR-005-authentification-duale.md) |
| 7 | Duplicate examples and sites | **Postponed to pass 2**: `brain/` no longer exists; `examples/company-repo/` remains the fixture read by the `server/crates/acl` tests; the fate of `site/` and `web/` depends on point 6 | [`architecture-modules.md`](../architecture-modules.md) |
| 8 | Phase 0 technical proof | **Done**: `tests/phase0/` suite (push replay through `:rev`, volume of a fetch after revocation); `tests/e2e/` suite on the real gateway | [`tests/phase0/`](../../tests/phase0/README.md), [`tests/e2e/`](../../tests/e2e/README.md) |

## Consequences

- `docs/decisions-a-trancher.md` becomes a redirect page to `docs/adr/`.
- Points 5 and 6 keep their row in "Questions still open" of [`docs/adr/README.md`](README.md) until they get their own record.
