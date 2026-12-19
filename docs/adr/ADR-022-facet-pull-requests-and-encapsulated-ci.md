# ADR-022 — Facet-scoped pull requests and encapsulated GitHub Actions CI/CD

## Status

Proposed, December 19, 2026. This record introduces the review and CI model that closes P-46 while preserving the confidentiality and integrity guarantees of ADR-015, ADR-019 and ADR-021. The implementation is staged by [`openspec/changes/add-facet-pr-and-encapsulated-ci/`](../../openspec/changes/add-facet-pr-and-encapsulated-ci/).

## Context

GitFacet currently serves one validated `main` branch through the native `FacetEngine`. A person with a narrow facet cannot use ordinary host pull requests, because giving that person access to a source GitHub repository grants access to the whole repository. CI logs, artifacts and comments are equally dangerous: they can expose whatever the job identity can read. The catalogue marks review, CI and search as unresolved in P-46, and identifies merge commits, branch names, refusal side channels and branch-specific rules as risks in P-04, P-13, P-14 and P-33.

PR #280 established service-account facet export primitives. The product also needs a GitHub Actions execution boundary without building a custom runner or secret vault. GitHub Actions remains the execution engine. GitFacet owns the authorization, the facet export, the mapping of a proposal to its checks, and the filtered proxy that returns only records the caller may see.

## Decision

1. **One CI repository per scope.** A configured CI scope is a normalized folder path such as `build/`. GitFacet materializes only that scope's facet into a dedicated private technical repository. The repository is opaque, tenant-isolated and never exposed as a customer-facing clone URL. The export uses the ADR-015 `agent-*` service account and the facet-export path from PR #280. A scope cannot read another scope's repository or objects.
2. **Two GitHub Actions providers.** Phase 1 uses a GitFacet-managed GitHub organization with per-tenant quotas, concurrency caps and an explicit compute budget. Phase 3 lets a customer connect a GitHub organization through a GitHub App and pay GitHub directly. BYO execution never receives a managed-org token, and managed execution never uses a customer installation. GitHub Actions is the only runner and workflow executor in both modes.
3. **The job facet is a dedicated service account.** Every scope job runs as its `agent-*` identity from ADR-015. It never runs as the PR author, reviewer or web session. The account receives exactly the scope's `.permissions`-derived rights, is bounded at `write`, and can be scheduled independently. This removes author under-privilege, administrator over-privilege and the identity ambiguity of cron jobs.
4. **Environment scope and authorization.** Variables, secrets and deployment approvals are keyed by `(repository, ci_scope_path, environment)`, for example `build/staging` and `build/production`. They are not repository-global and are not independently faceted per variable. The server resolves the caller's rights from the current `main` `.permissions` at the scope path. `admin` may manage names and values, edit workflow definitions, and approve protected production deployments. `write` may open or update proposals, run non-protected `ci` and `staging`, view variable names and filtered logs or artifacts, and never read secret values. `read` may view statuses, logs and artifacts. No grant produces the same response as a missing scope.
5. **Secret handling.** `gfct secret set` and the UI send a value over an authenticated request. GitFacet encrypts it client-side with the GitHub Environments API LibSodium public key and sends only the ciphertext to GitHub. The GitFacet database stores metadata, ciphertext references and audit events, never plaintext. `.env` import is an explicit, local command that parses key/value pairs and applies the same scope and environment checks. Secret values are never returned, logged, copied to PR runs or injected into production PR workflows.
6. **Workflow tampering protection.** A scope workflow directory has a `.permissions` file such as `build/.github/workflows/.permissions` with `inherit: false` and an `admin`-only `write` grant. The gateway and web mutation routes enforce this policy server-side before reading or writing workflow content. A non-admin cannot add a step that exfiltrates a secret, change an environment, weaken `permissions`, or alter a reusable workflow. Validation includes workflow syntax, action pin policy, scope path confinement and secret/environment references.
7. **Linear proposals anchored to `main`.** A proposal is a server-side linear commit chain based on the current `main` head. It does not carry a competing `.permissions` or `.org/` authority. Every read, write, review, approval and CI decision is evaluated against the current `main` `.permissions` and `.org/identities.yaml`; a revocation on `main` immediately caps or removes access from every open proposal. Initial phases reject proposal edits to `.org/` and `.permissions`. A later admin-only path may permit them only after `gfct validate` and `check_push` against current `main`, with an atomic compare-and-swap. No proposal can widen its own permissions.
8. **Filtered PR records.** Proposal existence, IDs, branch labels, diffs, comments, approvals, CI statuses, logs and artifacts are filtered on the server for the caller's current scope rights. Hidden paths and metadata return the same response as missing records. The `different-readers` rule rejects a commit whose changed paths do not have one common reader set, except the existing narrow rename and administrator metadata cases. Any new commit or permission revocation invalidates approvals and requires a fresh review.
9. **PR-to-CI synchronization.** Updating a proposal creates or replaces an ephemeral `pr/<id>` branch only in technical CI repositories for touched scopes. GitFacet records `facet_sha ↔ canonical_proposal_sha` in the FacetEngine metadata and starts GitHub `pull_request` workflows. Jobs requiring secrets are skipped or held for admin approval when a proposal is untrusted, crosses scopes, edits workflow files, or targets production. Production secrets are never injected into PR runs. GitHub check runs, logs, artifacts, deployment approvals and badges are projected back through the permission-filtered GitFacet API.
10. **Linear merge only.** A merge button replays or squashes the approved proposal onto the latest `main` under the repository push lock, re-runs `check_push`, validates the resulting rules, and writes one parent commit. A stale base requires rebase/review. Two-parent merge commits are forbidden. This avoids the `acl_store.rs` 503 merge-boundary problem and gives FacetEngine deterministic projection.
11. **Supported Actions features.** Scope workflows may use `pull_request`, `push` on `main`, `schedule`, manual `workflow_dispatch` inputs, `concurrency`, protected environment deployments, live status badges, logs and artifact retention. GitFacet exposes these features only through its filtered control plane and never exposes a technical repository token.
12. **Phasing.** Phase 1 delivers encapsulated CI on `main`, scope repositories, variables/secrets, logs, artifacts, approvals, crons and dispatch. Phase 2 delivers linear proposals, filtered review, PR checks and linear merge. Phase 3 delivers BYO GitHub organization support, quota hardening, replay/reconciliation and scale controls.

## Consequences

- Narrow-facet users gain review and CI without source-repository membership.
- GitHub Actions handles runner isolation, scheduling and deployment primitives, reducing GitFacet's trusted computing base.
- GitFacet must maintain technical repositories, webhook reconciliation, check mapping and a strict no-leak proxy.
- PR authors do not determine job privileges. Service-account rotation and revocation follow ADR-015.
- The first implementation rejects permission and identity edits in proposals, which keeps revocation immediate and the review model understandable. Admin-gated metadata proposals are a later phase.
- Managed execution has quota and ToS exposure. BYO GitHub is the scale path for customers who want direct billing and organization control.

## Rejected alternatives

- **Custom multi-tenant runners.** GitHub Actions already supplies isolated execution, logs, scheduling and environments. A custom runner fleet would increase the trusted surface and operational burden.
- **A custom Secret Vault.** GitHub Environments and LibSodium encryption provide the required write-only secret path. A second vault would duplicate storage and rotation semantics.
- **The PR author's facet as the job identity.** Authors may be too narrow for a build or too broad for a compromised workflow, and scheduled jobs have no author.
- **One technical repository for all scopes.** A workflow or token in one scope could reach another scope's objects and secrets.
- **Per-variable facets or repository-global environments.** They do not model folder inheritance and create authorization gaps when paths change.
- **Branch-carried `.permissions` or `.org/` directories.** ADR-016's model permits revocations to be bypassed on open branches and makes review metadata branch-dependent.
- **Ordinary two-parent Git merges.** They reintroduce P-04 projection ambiguity and the known merge-boundary failure.
- **Unfiltered GitHub-hosted PRs and logs.** They leak branch names, comments, artifacts or hidden content to users with a narrow facet.

## References

- [ADR-015 — `.org/identities.yaml` and service accounts](ADR-015-identities-and-service-accounts.md)
- [ADR-016 — multi-branch support](ADR-016-multi-branch.md), superseded
- [ADR-019 — repository admins from root permissions](ADR-019-repository-admins-from-root-permissions.md)
- [ADR-021 — native materialized `FacetEngine`](ADR-021-materialized-facets-engine.md)
- [`blueprint/hard-problems.md`](../../blueprint/hard-problems.md), P-04, P-13, P-14, P-33 and P-46
- [`openspec/changes/add-facet-pr-and-encapsulated-ci/`](../../openspec/changes/add-facet-pr-and-encapsulated-ci/)
- PR #280, facet export and service-account synchronization primitives
