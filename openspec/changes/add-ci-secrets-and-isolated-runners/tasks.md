# Implementation tasks

## 1. Permission format and policy authority

- [x] 1.1 Extend the `.permissions` parser and schema with optional `secrets.ci`, rejecting
  `secrets.local`, duplicate names, invalid names, reserved prefixes and more than 100 entries.
- [x] 1.2 Enforce the root, `inherit: false`, no-`@all` and effective-human-admin guardrails with
  generic `format` refusals. Keep legacy files without `secrets` valid.
- [x] 1.3 Add tests proving that a declaration-only edit does not create a visibility period or
  facet history rewrite, while a visibility edit still follows existing period semantics.
- [x] 1.4 Treat policy declarations on non-default branches as ordinary content until merge to
  `main`, consistent with ADR-024.

## 2. Workflow format and push control

- [x] 2.1 Validate root and folder `.gitfacet/ci.yaml` paths, strict YAML 1.2, size, symlink,
  case-variant and `.org/` exclusions.
- [x] 2.2 Validate `version: 1`, `jobs`, triggers, confined paths, service identity, one
  `secrets_from`, bounded timeout and non-empty command list against `main`.
- [x] 2.3 Require a human `admin` on the workflow folder for create, edit and delete. Require a
  human `admin` on every referenced secret folder for the relevant job changes, with opaque
  `non-autorise` responses for hidden folders.
- [x] 2.4 Add P-14 regression tests for an `app/` administrator attempting to point a job at a
  hidden `app/prod` folder.

## 3. Runner provisioning and sealed-box deposits

- [x] 3.1 Implement domain-separated SHA-256 repository-name derivation (`"secret"` vs `"nosecret"`
  prefixes), including BYO organization selection and idempotent provisioning.
- [x] 3.2 Create only the pinned bootstrapper workflow in empty private runner repositories and
  verify that names, commits and source content contain no tenant, repository or folder metadata.
- [x] 3.3 Add web and `gfct secret set|list|rm` flows for key retrieval, local `crypto_box_seal`
  encryption, ciphertext forwarding and declaration commits by a human folder admin.
- [x] 3.4 Add tests proving service accounts, non-admin callers, stale key ids and invalid quotas
  cannot list, deposit or remove secrets (with opaque refusals and no GitHub call on hidden or
  missing folders), and that plaintext is absent from logs and database writes.
- [x] 3.5 Implement declaration-first revocation and a bounded orphan reconciliation sweep with a
  documented grace period. Test a revert inside and outside that window.

## 4. Dispatch, claim and execution

- [x] 4.1 Persist non-secret `ci_runs` (with `workflow_digest`, `secrets_from`, `trigger_identity`,
  `branch_pushers`, and CI-minute usage) and `ci_branch_pushers` provenance only, failing branch
  pushes closed when provenance cannot be recorded. Refuse any secret name or value column.
- [x] 4.2 Dispatch only `{job_id}` to the derived runner repository. Enforce the unified
  anti-exfiltration check across every folder readable by `as` (including `secrets_from`) and every
  unmerged commit's provenance on `push:main`, `push:branch` and `pull_request`, failing closed on
  missing provenance and recording skipped jobs without hidden names.
- [x] 4.3 Pin and verify bootstrapper OIDC claims (issuer, audience, repository, workflow ref,
  unused numeric `run_id`, claim deadline), re-verify unchanged `as`/`secrets_from`/`workflow_digest`
  and fresh `main` rights on claim, atomically consume `queued` jobs recording `github_run_id`, and
  issue a single-use 15-minute scoped token, command list and `main` allowlist.
- [x] 4.4 Unset undeclared secrets, execute commands, report status with a job-scoped callback token
  and enforce timeout and CI-minute quotas.
- [x] 4.5 Enforce live `main` `read+` authorization on `GET /api/.../ci/runs?sha=...` (omitting
  hidden runs), single-run lookup (opaque 404), and on-demand log proxying (opaque 404).

## 5. Verification and handoff

- [x] 5.1 Add end-to-end tests for `push:main`, `push:branch`, no-secret jobs, secret jobs,
  revocation, folder rename, cache isolation and GitHub Free repository-secret behavior.
- [x] 5.2 Verify no requirement title in this change collides with any active canonical spec or
  unarchived change.
- [x] 5.3 Run the strict OpenSpec validator and document the result.
- [x] 5.4 Verify customer-owned installation selection, strict Bash execution, per-name secret
  bindings, idempotent upgrades, real shallow Git negotiation and revision-scoped PR checks.
- [x] 5.5 Document the customer installation and four live smoke tests in the BYO guide.

## 6. Managed Fly Machines and GitHub BYO (decision A2)

- [x] 6.1 Remove server-wide GitHub fallback. Prefer a verified workspace binding, default to
  configured Fly Machines, and fail closed otherwise. Display both choices in Settings.
- [x] 6.2 Provision separate Fly Apps, verify organization ownership and bind only explicitly
  declared process secrets. Skip secrets entirely for no-secret jobs.
- [x] 6.3 Negotiate Fly Vault or sealed-box deposits across web, gateway and CLI. Keep
  metadata-only listing, explicit deletion and bounded reconciliation on both providers.
- [x] 6.4 Migrate historical runs to BYO, persist unique machine IDs, verify exact Fly OIDC
  identities and keep scrubbed expiring output separate from execution records.
- [x] 6.5 Exercise strict Bash, multiline SSH key masking, orphan exclusion, PR check visibility
  and v1-to-v2 image upgrades with Git HTTP, a signed Unix-socket issuer and PostgreSQL.
