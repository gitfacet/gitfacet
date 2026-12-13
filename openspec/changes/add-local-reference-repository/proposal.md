# Proposal

## Why

The stress test of December 11, 2026 (1.3 GiB repository, 155,000 files, ~150 identities) and the load suite of pull request #87 trace most defects to one cause: the gateway and josh-proxy ask GitHub on every command.

- Every no-op `git` command costs ~2 s: the gateway calls josh-proxy twice (tip by GraphQL, then the pinned advertisement) and josh-proxy runs a `git fetch` and a `git ls-remote` against GitHub for each call, under a one-slot lock (#78, #79). The instance serves ~31 commands per minute whatever the number of clients.
- Reads after a new head wait behind that same queue and are refused with "access rules unavailable" under load (#86).
- A push downloads the full tree of the repository from GitHub through josh-proxy (`fetch --depth=1`, ~1.3 GiB) and lists 155,000 paths by GraphQL, whatever its size: 80-130 s and 3-4 GB of memory (#80).
- Two pushes on separate folders conflict: the second is rebuilt on the head read at its start, and GitHub refuses it at the end (#82).

Measured on the load suite of #87 (small profile, current `main`): with the upstream answering in 150 ms, a no-op command takes 2.0 s and 20 concurrent reads 38.7 s; with an upstream answering at once (a local repository), the same code gives 0.11 s and 1.42 s (845 commands per minute). What remains is josh-proxy's one-slot lock and its four upstream operations per read.

## What Changes

The gateway keeps a **local reference repository**: a disposable bare copy of the upstream repository (`<GITACL_REFERENCE_DIR>/<tenant>.git`, mode `0700`: defaulting to `<GITACL_STATE_DIR>/reference/<tenant>.git` in stateless OSS, or `/cache/reference/<tenant>.git` on the single encrypted-at-rest Railway Volume mounted at `/cache` alongside `/cache/josh` in SaaS, while `GITACL_STATE_DIR=/tmp/git-acl` stays ephemeral), strictly re-synchronized from GitHub at every start (warm Volume state may shorten startup, rebuilt from scratch if missing or invalid), that it alone synchronizes with GitHub. GitHub stays the source of truth: a push is confirmed only once GitHub accepted it, and on any difference GitHub wins.

- **Reads from a local copy.** The gateway keeps a reference repository; josh-proxy's upstream becomes an internal read-only Git service of the gateway that serves it; the advertisement of a view at a given head is cached (it never changes). A no-op command makes one head check on GitHub and no call to josh-proxy.
- **Performance guaranteed within a declared envelope** (repository size, files, identities, clients, pushes, disk and memory per repository), with settled values verified by measure. Two thresholds outside it: an instance short of disk or memory for a repository does not serve it (503, alert); a repository or load outside the envelope while resources suffice is still served without guaranteed durations, with an alert, an operator status and a warning line on each push; the reference repository is always on, including in the hosted multi-tenant offer.
- **Head check on every action.** For each Git request that serves repository data, the gateway reads the head of `main` on GitHub (one check of one or two HTTP requests, shared by simultaneous requests); a pack transfer is served only if the rights at its own check still allow it; if it moved, only the difference is fetched and the rules are reloaded when a permission file changed, then the action is served at the new head, never at an older one. If GitHub does not answer within a short head-check timeout (3 s), the action is refused (503). An action waiting for a rules reload is refused after 15 s, never served with old rights.
- **Conditional write.** A push is rebuilt on the reference repository (no full download), then written to GitHub with the expected previous value of `main` (`main` goes from H to C only if it is still H). One attempt only: on refusal, the gateway fetches only the difference, updates its copy, then refuses the push.
- **Concurrent pushes aligned on GitHub.** A push is refused at once with Git's standard "fetch first" status when `main` moved, exactly like GitHub; the author runs `pull --rebase`. Pushes through the gateway are queued per repository instead of refused, each checked at the head GitHub announces when it takes the write lock, so two pushes on folders invisible to each other are both accepted.

## Capabilities

### New Capabilities

- `reference-repository`: the local reference repository, its synchronization with GitHub (startup, head check on every action, after a push, after an outside write, during an outage), reads served from it, conditional writes, isolation.

### Modified Capabilities

- `controle-push`: "Write on the checked head" (conditional write on the reference head, concurrent-push rule), "Fast-forward only" (`fetch first` and English `fast-forward` line after upload), "Format and priority of refusals" (canonical refusal line format and code vocabulary aligned with the shipped English contract in `server/crates/acl/src/push_policy.rs`), "Push result read back from the upstream repository" (read back from GitHub, outcome unknown), "Upstream repository refusal" (write no longer goes through josh-proxy); added "Conditional write with an explicit expected value", "Pushes queued per repository".
- `image-deployable`: "No durable state" (preserves the OSS stateless rule and `saas-josh-pool`'s SaaS rebuildable Railway Volume + Postgres exception with no tokens written to the volume), "Readiness check endpoint", "Readiness answered from memory" (fixed-repository 10 s reuse / shared check + `/ready` outside `GITACL_MAX_CONNECTIONS`; multi-tenant `M12` + `READY_TTL=5 s` saturated fallback), "Readiness refresh time limit" (`GITACL_HEAD_CHECK_SECS=3`), "Confined upstream token" (josh-proxy no longer receives it), "Repacking never concurrent with a push" (pushes no longer go through josh-proxy), "Served addresses" (adds `GET /status`; the oidc discovery sentence moves unchanged to the added "Discovery address with oidc"); added "Readiness conditions" and "Operator status" (super-admins only, threshold states and counters).

## Impact

- Code (later pull requests, one per batch in `tasks.md`): `server/crates/gateway/src/push.rs`, `proxy.rs`, `limits.rs` (`GITACL_MAX_CONNECTIONS` counted in Git requests in flight with fast refusal, default 150, `/ready` outside it; `GITACL_MAX_CONCURRENT_PUSHES=8`), `lib.rs`, `config.rs` (`GITACL_REFERENCE_DIR`), a new `GITACL_HEAD_CHECK_SECS`, a new `GET /status` for super-admins only, `server/crates/core/src/acl_store.rs`, a new module for the reference repository and its internal Git service, `server/modules/policy-josh` (head and paths no longer read by GraphQL), `dist/entrypoint.sh` (`JOSH_REMOTE` to the internal service), and SaaS `/cache` Volume mount (`dist/Dockerfile.saas`, `dist/saas/entrypoint.sh`, `dist/saas/railway.toml`, `infra/modules/railway/main.tf` with `GITACL_REFERENCE_DIR=/cache/reference`).
- Tests: load suite of #87 (A1, B1, C1, D1, E1, I1 turn green across the batches; E1 adjusted, E2-E5 and R-RIGHTS added), phase0 and security suites re-run on the new josh-proxy upstream. That suite came with pull request #87, now merged (`tests/e2e/load/` is on `main`).
- No change to the permission model, the views, or the josh-proxy version (`r26.08.28` stays). Refusals keep the `remote: git-acl: denied: <path>: <code>: <explanation>` format (`server/crates/acl/src/push_policy.rs`), and a push whose base moved is no longer refused with `upstream`: it gets Git's standard `fetch first` status, plus the fixed line with the code `fast-forward` when the refusal comes after the upload.
- Relation to pending changes: this change supersedes batches 3, 4, 5 and 7 of the correction plan and the E1 scenario proposed by `add-load-robustness-requirements` (#87); keepalive during a push (#85) stays a separate change and is compatible.
- Out of scope: the product code itself; keepalive (#85); several gateway instances behind one address beyond what the conditional write already guarantees; the josh pool itself (#68). The reference repository is always on, including in the hosted offer.

## Reconciliation with current `origin/main`

The prerequisite batches are already on `origin/main`. Batch 1 (#84 and the partial #81 admission work) is in PR #92 (`6f18bf8`), Batch 2 (#83, `fix-truthful-push-outcome`) is in PR #89 (`540fa2be`), and keepalive (#85, `fix-push-keepalive`) is in PR #105 (`0036ffe6`), promoted by PR #116 (`53d6cb59`). The intermediate CAS fix from #91 is PR #136 (`fab9f61e`). It sends `--force-with-lease=refs/heads/<branch>:<H>` through the unpinned `josh-proxy` address. The current josh-proxy release does not forward that lease to GitHub, so only R3's direct GitHub push closes the remaining single-round-trip rollback window.

The settled implementation envelope is at most 2 GiB, 200,000 files, 200 identities / 500 grants, 100 simultaneous clients, and 6 pushes per minute per repository. Its budgets are at most 0.6 s for a no-op, 2 s for 20 simultaneous reads, p95 15 s for a push excluding queue wait, and 3 min to become ready. Stage 1 uses one vertically scaled Railway gateway on the persistent Volume from #119. Production is 100% Railway and does not use Hetzner VMs.
