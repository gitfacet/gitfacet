## Why

Pass 2 splits the gateway into a core and pluggable modules ([ADR-003](../../../docs/adr/ADR-003-architecture-modulaire.md), [ADR-007](../../../docs/adr/ADR-007-pipeline-multi-locataire.md)) to prepare the multi-tenant SaaS, and fixes three observed defects: josh-proxy's internal repository saturates beyond 32 packs under write load (#16), every write refusal from the upstream wrongly advises `git pull --rebase` (#23), and the scenario catalog poorly describes the "without `@all`" variant (#17). Reference plan: `docs/design/saas-multitenant-blueprint.md`, part 1 (batch A).

## What Changes

- **Split (#22)**: `gitacl-core` (types, interfaces, rules cache, pack maintenance, safe launching of `git`), `gitacl_gateway` library and `git-acl-gateway` binary, six modules (`tenant-single`, `identity-dev`, `identity-oidc`, `upstream-github`, `upstream-local-git`, `policy-josh`). New variable `UPSTREAM_BACKEND`.
- **Two-field identity**: `person` (name in the permission files) and `external_subject` (`sub` in OIDC); new variable `OIDC_USER_CLAIM`; the identity is checked before looking up the repository.
- **Pack maintenance (#16)**: the gateway itself repacks the packs of josh's internal repository (thresholds 20 and 28); the shell loop in `dist/entrypoint.sh` goes away; `GITACL_JOSH_DIR` replaces `GITACL_JOSH_LOCAL_DIR` (still read).
- **Upstream refusal (#23)**: four fixed explanations depending on the cause, always under the `amont` code.
- **Catalog (#17)**: wording of the "without `@all`" variant fixed; the `examples/company-repo/` fixture moves to `server/crates/acl/tests/fixtures/`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `controle-push`: upstream repository refusal classified by cause.
- `identite`: two-field interface, `OIDC_USER_CLAIM`, identification-then-repository order, origin of the discovery.
- `image-deployable`: pack maintenance by the gateway (thresholds, exclusion of pushes only, external josh), optional variables.

## Impact

- Code: `server/` (new crates), `dist/entrypoint.sh`, `dist/assemble.sh`, `tests/e2e/` suites (`UPSTREAM_BACKEND=local-git`, new `run-endurance.sh`), `.github/workflows/ci.yml` (`e2e-endurance` and `e2e-multitenant` jobs).
- No change for `cli/` or `web/`.
- Security hardening (PR #32) unchanged.
