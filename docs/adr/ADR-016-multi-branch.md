# ADR-016 — Multi-branch support with branch-carried permissions

## Status

**Superseded, December 16, 2026.** The multi-branch implementation described by this ADR is
retired for V1. GitFacet now exposes and accepts only the repository's configured default branch
(`main` by default). The gateway, Josh, and the reference repository deliberately hide every
other branch and all tags. Pushes that target another branch, create or delete a branch, or update
a tag are refused with `Code::Branch` and a hint to rebase locally onto the default branch and
push `main`.

This decision keeps the first production version's permission state, filtered view, object
advertisement, and write base aligned to one upstream head. It removes branch-carried permission
drift and the associated hidden-branch disclosure, CAS, multi-want staging, and review-workflow
promises. A future multi-branch design requires a new ADR with an explicit product decision.

The historical implementation and its rationale remain below for reference. They are no longer
the product contract.

## Context

The gateway currently treats `main` as the only served and writable branch. `App::advertise` and `App::upload` in `server/crates/gateway/src/proxy.rs` pin one head and one filter, `pktline` rewrites a two-ref advertisement, and `push.rs` accepts one `refs/heads/main` command. `ReferenceRepository` mirrors only `tenant.branch`, while `AclStore` and the ACL history code describe their first-parent walk as the history of `main`.

Issue #118 requires permissions to travel with each branch. A branch's current commit `H_B` is therefore the sole authority for its `.org/` directory and every `.permissions` file. The local reference repository introduced by #90 must mirror all heads, while preserving its upstream CAS, isolation, bounded caches, readiness behavior, and read-back semantics. The gateway must serve several filtered branch views without leaking hidden branch names, hidden paths, or membership.

The identity directory follows ADR-015. New repositories use `.org/identities.yaml` version 3. Repositories still carrying `.org/users.yaml` version 2 remain readable through the compatibility path. Groups and folder permissions remain branch-local.

## Decision

1. **Evaluate each branch independently.** For every advertised branch `B`, load and validate `.org/identities.yaml` v3 or the `.org/users.yaml` v2 fallback, `.org/groups/*.yaml`, and `**/.permissions` at `H_B`. `acl.resolve_person(claimed)` is performed at that head (`Ok(Person::{Derived, Bound, Pending})` or `Err(DirectoryError::{Unlisted, NameTaken})`). `Unlisted` or `NameTaken` omits only that branch. An identity rejected on every served branch receives `403 ACCESS_DENIED`. An identity listed on at least one branch but with no visible content on all listed branches receives `403 git-acl: no access to this repository`. A rules failure on `main` keeps the existing 503 and readiness fail-closed behavior. A deterministic failure on a non-default branch isolates that branch and records `ALERT branch rules unavailable`; a transient upstream or Josh failure still returns the existing 503 or 502.

2. **Keep operator status tied to the default branch.** `GET /status` checks super-admin status at `default_branch`, currently `main`. An unmerged branch cannot grant operator metrics visibility. The early memory-only `admit_push` check inspects `last_branches` and returns `403 ACCESS_DENIED` only when `last_branches` is known, every branch in `last_branches` has cached rules in `AclStore`, and every cached branch rejects the caller. This prevents a feature-branch-only directory entry from being rejected before its branch is loaded.

3. **Delete only non-default branches with branch-local authority.** Deleting `default_branch` is always `Code::Branch`. For any healthy non-default branch deletion (`B != default_branch`), if `B` does not exist in `BranchSnapshot` or the caller is not a super-admin resolved at `H_B` (`Ok(...)` with admin flag), the gateway returns one indistinguishable `Code::Unauthorized` refusal so absent, hidden, and unauthorized healthy branches produce the exact same response (`cmd.old == V_B` is verified only after confirming `B` exists at `H_B` and the caller is a super-admin at `H_B`), then executes `--force-with-lease=refs/heads/<B>:<H_B> :refs/heads/<B>` and runs a bounded uncached read-back confirming the ref is absent before local pruning. Because authorization is branch-local, two bounded residual side channels remain when testing `B` for existence: a non-default branch whose `H_B` carries deterministically invalid rules fails rules loading with generic HTTP `503` (differing from `Code::Unauthorized` for an absent branch, alongside transient `503`/`502`), and resolving rules for an uncached existing branch has a different timing class than an immediate absent-branch lookup; hidden OIDs, paths, and members are never disclosed.

4. **Permit safe non-fast-forward updates only for non-default super-admins.** Fast-forward updates use per-branch CAS. `main` is always fast-forward-only. A super-admin at `H_B` may rewrite a non-default branch only when the advertisement CAS matches, the exact upstream lease still equals `H_B`, and the history-cutoff and replay invariants in the design hold. Unfiltered views may replay only commits with a common ancestor and valid ACL state. A filtered view cannot rewrite commits before its promotion boundary. Merge commits and unsafe orphan histories are refused.

5. **Create branches from a currently advertised visible tip.** An authenticated directory member with write rights may create a valid `refs/heads/<B>` branch, subject to a pre-creation `GITACL_MAX_BRANCHES` ceiling guard under the write lock (`Code::Branch` once `branches >= GITACL_MAX_BRANCHES`, so gateway pushes cannot trigger repository-wide `503` unavailability and super-admin deletions remain operational at the ceiling) and a per-caller hourly rate limit `GITACL_BRANCH_CREATES_PER_HOUR` (default `10`, `Code::RateLimit`, inactive in `dev` unless explicitly set). The source is a visible branch `S` whose current view tip `V_S` is the exact parent of the first new commit, or whose tip is the exact new tip for a zero-commit creation. Several branches can share that visible tip while their upstream heads differ, because the difference is hidden from the caller. The source upstream head `H_S` is then resolved with deterministic tie-breaking: the default branch when it is among the matches, otherwise the single upstream head they share, otherwise the source is ambiguous. Orphan roots, stale ancestors, ambiguous sources, merges, hidden namespaces, multiple commands, and invalid names are refused. Creation uses an empty expected value lease and bounded read-back. A hidden existing branch can still cause a create-only CAS refusal, which is an unavoidable branch-name existence oracle; its OID and contents are never exposed.

6. **Advertise and serve branches through isolated pinned views.** One upstream `ls-refs` with `ref-prefix refs/heads/` synchronizes a `BranchSnapshot`. The gateway advertises `HEAD` only when the default branch is visible, followed by lexicographically sorted visible heads. `PinnedView { tip, caps }` is branch-independent and cached by `(RepoKey, head, filter_sha256)`. A single distinct `(H, F)` upload streams directly from pinned Josh. Multiple distinct pairs are assembled in a mode `0700` ephemeral bare repository below `state_dir/uploads/` with hardened Git configuration and no alternates. `App::announced` is keyed by `(RepoKey, issuer, external_subject, view_tip)` and arrival validation rechecks exact tip equality against a fresh `BranchSnapshot` before any object is sent.

## Consequences

- Branches can carry independent membership, folder permissions, history cut-offs, and ACL caches. A change to `main` does not automatically revoke access granted by a stale, unmerged branch.
- Offboarding has an explicit operational consequence. Removing a person from `.org/identities.yaml` on `main` does not revoke read or write access on a pre-existing unmerged branch whose directory still lists that person. Complete offboarding requires revoking the user's OIDC or workspace credential through Clerk or Google Workspace and/or deleting or updating stale branches.
- A broken non-default branch no longer takes down healthy branches. A broken default branch remains a repository-wide availability failure so `/ready` and existing fail-closed guarantees are preserved.
- Per-branch CAS leases allow concurrent updates to independent heads to queue on the #90 per-repository write lock without false `fetch first` conflicts. The upstream remains authoritative and all writes are confirmed by uncached read-back.
- Mirroring all heads and assembling multi-want uploads increases bounded disk, object, and cache use. The soft envelope is `branches <= 50` with an alert, status signal, and push notice. `GITACL_MAX_BRANCHES` defaults to `200`: repositories at `branches <= 200` remain served (keeping reads, updates, and super-admin deletions available at the ceiling), gateway branch creations are refused before reaching `branches > GITACL_MAX_BRANCHES` alongside `GITACL_BRANCH_CREATES_PER_HOUR=10`, and external upstream snapshots strictly above `GITACL_MAX_BRANCHES` fail safely with `503`.
- Tags remain excluded, and the web reader and MCP branch picker are deferred. Existing clients continue to use the default branch when it is visible.

## Rejected alternatives

- **One repository-wide directory on `main`.** This violates branch-carried permissions and would either leak membership or revoke a still-authorized unmerged branch.
- **Advertise every upstream branch before authorization.** Branch names themselves can disclose confidential work and would make hidden branch existence observable.
- **Use a single global view filter.** Filters and history cut-offs depend on both the branch head and the identity. Sharing one filter would mix permission states from unrelated histories.
- **Permit arbitrary force pushes or bare `--force`.** That would bypass branch-local CAS and allow clobbering concurrent commits or replaying history before a promotion boundary.
- **Borrow objects from `ReferenceRepository` for multi-want uploads.** This would break SEC-03 and permit a filtered client request to reach hidden reference objects.
- **Make branch creation accept any reachable ancestor.** A user could fork from a commit made before their write right was revoked. Creation therefore requires the exact current advertised source tip.

## References

- [GitHub Issue #118](https://github.com/gitfacet/gitfacet/issues/118)
- [ADR-015 — `.org/identities.yaml` and service accounts](ADR-015-identities-and-service-accounts.md)
- [ADR-002 — Push control](ADR-002-controle-push.md)
- [OpenSpec proposal](../../openspec/changes/archive/2026-12-15-add-multi-branch-support/proposal.md)
- [#90 local reference repository proposal](../../openspec/changes/add-local-reference-repository/proposal.md)
- [`proxy.rs`](../../server/crates/gateway/src/proxy.rs), [`push.rs`](../../server/crates/gateway/src/push.rs), [`pktline.rs`](../../server/crates/gateway/src/pktline.rs)
- [`ReferenceRepository`](../../server/modules/reference-repository/src/lib.rs), [`AclStore`](../../server/crates/core/src/acl_store.rs), [`push_policy.rs`](../../server/crates/acl/src/push_policy.rs)
