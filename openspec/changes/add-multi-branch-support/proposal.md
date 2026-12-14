# Proposal

## Why

GitHub Issue [#118](https://github.com/gitfacet/gitfacet/issues/118) asks the gateway to serve and write more than `main` while keeping permissions carried by the branch. Today `proxy.rs`, `pktline.rs`, `push.rs`, and the reference repository treat `tenant.branch` as one branch. A repository can therefore contain feature or pull-request branches, but clients cannot see or update them through git-acl.

The branch itself must be the authority. Each branch head can carry a different `.org/identities.yaml` or `.org/users.yaml`, groups, and folder permissions. A design that evaluates only `main` would either disclose hidden branches or revoke access that remains intentionally present on an unmerged branch. The local reference repository from #90 provides the synchronization and isolation boundary needed to mirror all heads and perform branch-specific CAS writes.

## What Changes

- Mirror `refs/heads/*` into one private reference repository per tenant using one shared `ls-refs` and `--prune --no-tags` synchronization.
- Resolve identities, directory membership, permissions, history cut-offs, and views independently at each branch head `H_B`.
- Advertise only visible heads, with `HEAD` pointing to the configured `default_branch` only when that branch is visible. Exclude tags and all non-head namespaces.
- Serve a single-branch fetch through the existing pinned Josh fast path and combine multiple distinct branch views in an isolated ephemeral bare repository.
- Accept branch updates, creation, non-default super-admin deletion, and guarded non-default super-admin force-pushes with exact branch leases and bounded uncached read-back.
- Expand cache keys and bounded capacities for branch heads while preserving #90's upstream-authoritative synchronization, readiness, per-repository write lock, and SEC-03 isolation.

## Capabilities

### `vue-filtree`

Modify the reference-only advertisement, visibility, linear history, per-branch identity resolution, pinned view, arrival revocation, and deterministic failure isolation requirements. The default branch retains the canonical fail-closed behavior. Non-default branch failures are isolated to that branch.

### `resolution-droits`

Modify `"A single reference state per request"` so every directory, group, and permission evaluation binds strictly to the target branch head `H_B` (with `main` as the default-branch specialization), preserving canonical read and no-self-elevation invariants.

### `controle-push`

Modify branch namespace validation, per-branch authorization and CAS, creation/deletion/force-push semantics, replay and history-cutoff checks, read-back outcomes, and the #90 English refusal contract. Preserve temporary repository isolation and all-or-nothing validation.

### `reference-repository`

Apply on top of #90's `reference-repository` capability. Mirror all heads with `BranchSnapshot`, retain startup/head-check/readiness and internal read-only service guarantees, and add branch-aware synchronization, cache envelopes, per-branch leases, and multi-want upload staging.

## Non-goals

- Tags (`refs/tags/*`) remain excluded.
- Multi-ref pushes such as `git push --all` remain refused with `Code::Branch`.
- The web reader's branch picker and an MCP branch picker are deferred to a follow-up.
- This change does not alter the ACL grammar, role keywords, folder granularity, or commit-author checks.
- This change does not make arbitrary force-pushes safe. Only the specified non-default super-admin path is allowed.

## Dependencies & Reconciliation

- **#90 `add-local-reference-repository` R1/R2/R3.** #118 is applied after the local bare reference repository, shared head checks, per-repository write lock, direct upstream CAS, read-back table, internal read-only Git service, and envelope/readiness work. The #118 delta retains every #90 reference-repository and `controle-push` requirement and extends it with branch-aware behavior.
- **#91.** Per-branch writes use `--force-with-lease=refs/heads/<B>:<H_B>`. The stale-lease and rollback handling follows the existing `fetch first` precedence.
- **#89.** Positive uncached read-back wins over a write error. Unknown outcomes remain `push outcome unknown`.
- **ADR-015.** New repositories use `.org/identities.yaml` v3. `.org/users.yaml` v2 remains a read-compatible fallback. A repository carrying both forms is invalid according to ADR-015. `.org/groups/*.yaml` and `**/.permissions` remain branch-local.
- **Default branch configuration.** The current `TenantContext.branch` value is `main`. Implementation introduces or derives an explicit `default_branch` while preserving `main` as the deployed default and the `/status` authorization anchor.

## Impact

The implementation is split into the M1, M2, and M3 batches in [`tasks.md`](tasks.md). It touches gateway, core, ACL, and reference-repository code during implementation. This proposal itself changes only ADR and OpenSpec planning artifacts.
