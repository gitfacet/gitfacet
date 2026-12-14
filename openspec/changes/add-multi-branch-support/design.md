# Design

## 1. Baseline and invariants

The implementation follows the symbols already present on `origin/main` and the sequencing of #90 R1/R2/R3.

- `TenantContext.branch` is currently `main`. Add an explicit `default_branch` at the tenant/session boundary, defaulting to this value, and thread it through `RepoSession`, `ReferenceRepository`, readiness, `/status`, advertisement builders, and push routing. Existing single-tenant configuration therefore remains `main`.
- `ReferenceRepository` remains one private bare repository per `(tenant.id, tenant.repo)`, mode `0700`, with its own `write_lock`, upstream authorization, and internal read-only service. The repository is an implementation detail and never a client object source.
- `AclStore` continues to cache parsed rules by `(RepoKey, head)` and `(RepoKey, tree)`, views by `(RepoKey, head, identity)`, and history/chain state by `(RepoKey, head)`. A branch head is a `head` in these keys. No cache may use only `RepoKey` for permission-bearing data.
- All branch operations use the upstream as the source of truth. A write is accepted only after the #89 read-back decision table proves the result. The #90 per-repository write lock serializes checks, replay, and upstream writes, while branch-specific leases prevent unrelated branches from creating false conflicts.
- `ReferenceRepository` and temporary upload repositories never share alternates. The only repository allowed to use reference objects for a replay is the per-push private work repository described by the existing `controle-push` isolation requirement. Multi-want upload staging always fetches from pinned Josh through loopback.

## 2. Branch snapshot and synchronization

### 2.1 Upstream `ls-refs`

Extend `ReferenceRepository::remote_head` and the HTTP v2 request builder currently named `ls_refs_request_body` to request `ref-prefix refs/heads/`. Parse every advertised `refs/heads/<branch>` OID into a `BranchSnapshot`.

```text
BranchSnapshot {
    heads: BTreeMap<String, String>, // branch name -> lower-case 40-hex OID
}
```

The parser accepts `HEAD` and symref metadata for diagnostics but stores only heads. Tags, peeled tags, `refs/pull/*`, and every non-head namespace are discarded. A malformed OID, duplicate branch with different OIDs, missing `default_branch`, or an upstream response that exceeds the configured response limit fails the synchronization. `BranchSnapshot` is immutable for one check and is passed to advertisement, push admission, arrival validation, and read-back code.

The shared checker in `reference-repository/src/lib.rs` still coalesces simultaneous checks. Its result is a snapshot plus the generation timestamp. A snapshot is never used after a newer successful check has been selected for the same request. The default branch OID remains available as `remote_head` for #90 readiness compatibility.

To support memory-only push admission (`admit_push` and `may_write_somewhere`) without stale single-branch assumptions, add `last_branches` alongside `App::last_head` in `server/crates/gateway/src/proxy.rs`:

```rust
last_branches: Mutex<Bounded<RepoKey, (BranchSnapshot, Instant)>>, // capacity HEADS_KEPT (1024)
```

Every successful branch synchronization (`current_branches`, post-push synchronization, and readiness refresh) atomically replaces `(BranchSnapshot, Instant)` in `last_branches` while updating `last_head` with `snapshot.heads[default_branch]`. Any upstream branch addition, advance, rewind, or deletion immediately invalidates the prior `BranchSnapshot`: deleted branches vanish immediately from `last_branches`, and newly added branches whose heads are not yet cached in `AclStore` immediately cause `admit_push` and `may_write_somewhere` to stay fail-open (never prematurely rejecting an identity or capping at `NO_WRITE_BODY_CAP` before reading the target branch).

### 2.2 Reference mirror

Replace the single-branch fetch refspec with:

```text
+refs/heads/*:refs/heads/*
```

and retain `--prune --no-tags --quiet`. The fetch runs under `ReferenceRepository::write_lock` after the snapshot check. After a successful fetch, enumerate local `refs/heads/*` and delete any ref absent from the snapshot. If a ref moved backwards, the upstream snapshot wins and an alert is logged without paths or identities. On startup, a missing, empty, or invalid bare repository is rebuilt before readiness can become 200.

`ReferenceRepository::read_head` stays for the default branch. Add `read_heads` or an equivalent bounded `for-each-ref` method returning all local heads. Add `branch_head(branch)` and `contains_commit` helpers that validate a branch name and OID before invoking Git. The existing `permission_files_at`, `permission_tree_digest`, `all_paths_at`, `exact_renames_at`, and history helpers take an explicit head and therefore work for any branch after comments and error strings stop saying only `main`.

A successful synchronization publishes the snapshot and local refs atomically from the request's perspective. For counts above the soft envelope of `50` and at or below `GITACL_MAX_BRANCHES` (default `200`), including at `branches == GITACL_MAX_BRANCHES`, the repository remains served — `/status` reports the condition, accepted pushes include the fixed envelope notice, reads and existing-branch updates stay available, and super-admin deletions remain operational so branches can always be pruned through the gateway. Only if the upstream snapshot strictly exceeds `GITACL_MAX_BRANCHES` (`branches > GITACL_MAX_BRANCHES`, reachable only via direct external upstream writes) does the repository fail safely with a generic `503` and `ALERT branches ceiling`; no partial snapshot is advertised.

### 2.3 #90 ordering

The operation order remains the #90 order. Check upstream snapshot, fetch missing objects and prune refs, determine changed permission files across all changed heads, load default-branch rules before switching readiness, and then evaluate the caller's branch views. A non-default deterministic rules error is stored against that branch and does not block healthy branches. An upstream timeout, `RulesError::Unavailable`, or `UpstreamDenied` remains request-level 503 or 502 as in #90.

## 3. Branch-local identity and ACL evaluation

For each candidate branch `B`, use `H_B = BranchSnapshot.heads[B]` and evaluate all of the following at that commit.

- `.org/identities.yaml` version 3 is preferred. `.org/users.yaml` version 2 is accepted only as the ADR-015 compatibility fallback. Both present is invalid.
- `.org/groups/*.yaml` is read from `H_B` and cannot borrow a group map from another branch.
- Every `.permissions` file, including the root and nested directories, is read from `H_B` and through the branch's first-parent history for cut-off calculation.
- Resolve the claimed identity with `acl.resolve_person(claimed)` at `H_B`. The result is `Ok(Person::{Derived, Bound, Pending})` or `Err(DirectoryError::{Unlisted, NameTaken})` as defined in `server/crates/acl/src/directory.rs`. The issuer and external subject are retained in the request identity and used for announcement keys.

The branch evaluator returns one of `Hidden`, `Visible(PinnedView)`, `Unlisted`, `NameTaken`, `Empty`, or a deterministic/transient error. `Unlisted` and `NameTaken` are branch-local authorization outcomes. A branch in either state is omitted from advertisement and never mentioned in logs or errors. If every served branch is `Unlisted` or `NameTaken`, return `403 ACCESS_DENIED`. If at least one branch lists the caller but every listed branch computes `None`, return `403 git-acl: no access to this repository`. `NameTaken` on one branch does not poison another branch that resolves cleanly.

The early memory-only path in `App::admit_push` must inspect cached `(RepoKey, head)` rules across `last_branches`. It returns `ACCESS_DENIED` only when `last_branches` is known, every branch in `last_branches` has cached rules in `AclStore`, and every cached branch rejects the caller (`Err(DirectoryError::{Unlisted, NameTaken})`). If `last_branches` is empty/unknown or any branch in `last_branches` is not currently cached, `admit_push` must not reject early so a caller listed only on an uncached feature branch is never falsely blocked. The full body path resolves the target branch before applying the final write decision.

This is an intentional security boundary. Removing a member from `.org/identities.yaml` on `main` does not revoke read or write access on a pre-existing unmerged branch whose `.org/identities.yaml` still lists that member. Complete offboarding therefore requires revoking the user's OIDC or workspace credential through Clerk or Google Workspace and/or deleting or updating stale branches.

`GET /status` uses `default_branch` only. It resolves the caller at `H_default` and requires super-admin status there. The implementation must not use a branch on which the caller was promoted but that is not merged into the default branch.

## 4. Pinned views and advertisement

### 4.1 `PinnedView`

The existing `pktline::Advertisement` contains a rendered body and a tip. Introduce a branch-independent cached value:

```text
PinnedView {
    tip: Option<String>,           // Josh view tip (40 hex), None for an empty filtered view
    caps: String,                  // hardened v0 capabilities
    filter: String,                // retained for the Josh URL
    filter_sha256: String,
    bounds: Vec<(String, String)>, // optional diagnostics, never sent to clients
}
```

Cache it in `App::advertisements` by `(RepoKey, head, filter_sha256)`. The cache value must not contain the branch name. A view can be rendered under several branch names when the same branch head and filter produce the same Josh tip. The visible branch set is rendered dynamically for each caller and snapshot.

`AclStore::compute_view`, `history_at`, `chain_at`, and `moves_at` use the first-parent history beginning at `H_B`. Replace comments and diagnostics that say `main` with `the branch tip` or include the branch name. The linearity check remains fail-closed. A branch with an invalid deterministic rule state cannot be converted into a wider filter.

### 4.2 Upload-pack advertisement

`GET info/refs?service=git-upload-pack` performs one shared `ls-refs`, synchronizes the reference repository, and evaluates branches in lexical order. It emits:

1. `HEAD` with `symref=HEAD:refs/heads/<default_branch>` only when the default branch is visible.
2. One `refs/heads/<B>` line per visible branch, sorted by bytewise branch name.
3. No tag, pull-request, or hidden head line.

When the default branch is hidden but another branch is visible, the response contains only the visible branch lines and no `HEAD` symref. A caller with no visible branch receives the directory-level 403 described above. Empty visible views are omitted from the advertisement and produce the existing no-access 403 if no non-empty branch remains.

`GET info/refs?service=git-receive-pack` uses the same visible branch evaluation and advertises each writable branch at its caller-specific `V_B`. It may include a zero OID for an authorized branch creation namespace only when the client is asking for a create operation through the normal Git protocol. The implementation must not advertise hidden existing branch names.

### 4.3 Per-branch deterministic failure isolation

For `default_branch`, `RulesError::Invalid`, `ViewError::Period`, and `ViewError::NonLinear` preserve the current generic HTTP 503 and `/ready` 503 behavior. For a non-default branch, omit only that branch, log `ALERT branch rules unavailable` without branch paths or identities, and continue advertising healthy branches. A receive-pack request explicitly targeting that broken branch gets HTTP 503 with a generic rules-unavailable message. `RulesError::Unavailable` and `UpstreamDenied` remain request-level failures and are not silently converted to branch omission.

## 5. Upload-pack arrival authorization and isolation

### 5.1 Announcement key and arrival check

Replace the current `AnnounceKey = (RepoKey, user, tip)` with a key containing the authenticated issuer and external subject, never a repo-wide `user` string:

```text
(RepoKey, issuer: Option<String>, external_subject: String, view_tip: String)
```

The value is a bounded vector of `AnnouncedBranch { branch, head, person, at }`. On advertisement, record every branch that authorized the view tip. The record is retained for `ANNOUNCE_RETENTION` and contains no filter or path.

At `POST git-upload-pack` arrival, parse all v0 wants with `pktline::parse_upload_request`. Every requested want `W` MUST equal an exact authorized view tip OID — never merely an ancestor or reachable object — by satisfying at least one of the following for an existing branch `B` in the fresh `BranchSnapshot` at arrival head `H_B'`:

- `W` was recently announced for `(RepoKey, issuer, external_subject, W)` on `B` at head `H_B`, and `H_B' == H_B`.
- `W` was recently announced for `(RepoKey, issuer, external_subject, W)` on `B` at head `H_B`, `!permissions_changed(H_B, H_B')`, and the pinned view at `H_B` remains valid.
- The caller's fresh recomputed view tip `V_B'` of `B` at `H_B'` equals `W` (`W == V_B'`).

If `W` was recently announced for this caller and none of the above holds (for instance, every authorizing branch was deleted or changed permissions so `W` is no longer a valid current or pinned view tip), return HTTP 503 with `Retry-After: 1` and `git-acl: view changed, retry the command`. If `W` was not recently announced for this caller and does not equal any currently visible branch's view tip `V_B'` (including non-tip ancestors, unadvertised commits, or objects from hidden branches), return HTTP 403 `git-acl: unadvertised object`. Hidden branch names, identities, and paths never appear in either response.

### 5.2 Single and multi-want paths

If all wants resolve to one distinct `(H, F)` pair, use the existing direct URL `{repo}.git@{H}{F}.git/git-upload-pack` and relay the response. This preserves the fast path for ordinary single-branch fetches.

For two or more distinct pairs, create `state_dir/uploads/<pid>-<seq>-<nanos>` with mode `0700`. The directory is a bare repository owned by the gateway and is deleted when `HoldSession` drops the response stream, including cancellation and client disconnect. It has no alternates and receives hardened configuration:

```text
uploadpack.allowAnySHA1InWant=false
uploadpack.allowReachableSHA1InWant=false
uploadpack.allowTipSHA1InWant=false
uploadpack.allowFilter=false
protocol.version=0
```

For each pair, fetch the pinned ref from loopback Josh, assert `rev-parse` equals `W`, and let Git deduplicate shared filtered objects. Invoke `git upload-pack --stateless-rpc <ephemeral_dir>` and stream stdout. No multi-want response is served from `ReferenceRepository`.

## 6. Push protocol and branch authorization

### 6.1 Command parsing and namespaces

`pktline::ReceiveRequest` continues to parse one command list and one pack. More than one command is always `Code::Branch` for #118, including a combination of a branch update and a deletion. Accept only `refs/heads/<B>`. Tags and all other namespaces are `Code::Branch`. Validate `<B>` with Git's `check-ref-format --branch` rules and an explicit maximum length before reading or replaying the pack. `refs/heads/<default_branch>` (`refs/heads/main` by default, from `TenantContext.branch`) is the default branch.

The advertisement CAS value for branch `B` is `V_B`, the caller's view tip at `H_B`. A normal update requires `cmd.old == V_B`. A mismatch is `Code::FastForward` and does not disclose the current upstream OID.

### 6.2 Ordinary update

For `cmd.old != ZERO_ID` and `cmd.new != ZERO_ID`, resolve `B` at `H_B` and require a listed identity with write rights for every changed path. `check_push` receives the branch-local ACL, permission files, all paths, and the commits parsed from the isolated work repository. It retains the canonical priority in `Code::rank` and the zero-leak refusal rendering.

A fast-forward update must satisfy `is_ancestor(V_B, cmd.new)`. Replay the verified commits onto `H_B` and write with:

```text
git push --force-with-lease=refs/heads/<B>:<H_B> <replayed>:refs/heads/<B>
```

There is no `+` and no bare `--force`. Concurrent changes to another branch do not alter this lease. The per-repository write lock still serializes the upstream write and all #90 read-back operations.

### 6.3 Branch deletion

`cmd.new == ZERO_ID` is deletion.

- Deleting `default_branch` always returns `Code::Branch`, including for a super-admin.
- For `B != default_branch`, consult `BranchSnapshot` first (without calling `rules_at`, `filter_at`, or `pinned_advertisement` when `B` is absent): if `B` is absent from `BranchSnapshot`, return `Code::Unauthorized` immediately. If `B` is present at `H_B`, load rules and resolve the caller at `H_B`; if `B` is healthy and the caller is not a branch-local super-admin at `H_B` (including `Unlisted`, `NameTaken`, a writer, or a folder-admin), return the exact same `Code::Unauthorized` refusal with no branch-existence, branch-history, hidden-path, or membership detail.
- Only after confirming that `B` exists at `H_B` and the caller is a super-admin at `H_B`, check `cmd.old == V_B`; a mismatch returns `Code::FastForward`. For healthy non-default branches, absent, hidden, and unauthorized deletions therefore return the exact same `Code::Unauthorized` response. Two bounded residual side channels remain inherent to branch-local rules evaluation (paralleling the creation CAS oracle in §6.5): (1) if an existing non-default branch carries deterministically invalid rules (`RulesError::Invalid`), rules loading at `H_B` fails with generic HTTP `503` (per §4.3) rather than `Code::Unauthorized`, and transient upstream/rules outages return `503`/`502`; and (2) uncached existing branches load rules at `H_B` before refusing, creating a timing difference relative to absent branches. In all cases, hidden branch OIDs, paths, permission files, and directory members are never disclosed.
- Execute `git push --force-with-lease=refs/heads/<B>:<H_B> :refs/heads/<B>`. The empty destination is a deletion, and the exact lease prevents deleting commits added concurrently.
- Perform bounded uncached `ls-refs` or `remote_head` read-back across all `refs/heads/*`. Return success only after `<B>` is absent, then prune the local ref. If the command reports failure or interruption, follow the #83 read-back cases. An upstream rejection remains `Code::Upstream` only when the status line and negative read-back prove refusal. An inconclusive result is `push outcome unknown`.

### 6.4 Non-fast-forward updates

If `!is_ancestor(V_B, cmd.new)`, apply these rules.

- `default_branch` is always `Code::FastForward` for every identity.
- A non-default branch is `Code::FastForward` for every non-super-admin.
- A super-admin resolved at `H_B` may continue only when `cmd.old == V_B`, the upstream exact-base lease equals `H_B`, and the replay invariants below pass.

For an unfiltered view (`view.bounds.is_empty()` with `:/`, therefore `V_B == H_B`), isolate a repository containing `V_B` and current upstream heads. Find the nearest existing upstream anchor commit `M` reachable from current upstream history via `rev-list --reverse --topo-order --parents <cmd.new> --not <all current upstream H_S>` (or `M = cmd.new` when resetting backwards to an existing ancestor commit with 0 new commits); fail with `Code::Branch` if `cmd.new` is an orphan history with no ancestor in the upstream repository. If the commits above `M` form a linear chain `C_1..C_n`, replay `C_1..C_n` in order onto `M` (`tip = M` when `n == 0`), preserving author, committer, message, and timestamps while replacing parents (never replaying onto `H_B`, which would turn a rewrite into a fast-forward). If the graph has a merge commit, return `Code::Merge`. Validate every commit in `C_1..C_n` against the ACL, format, file-size, `different-readers`, and super-admin-retention rules at `H_B`. The resulting tip `C` must leave valid `.permissions` and `.org/` files with at least one super-admin. A candidate whose history has no common ancestor with the repository is `Code::Branch`.

For a super-admin recently promoted on `B`, `!view.bounds.is_empty()` and `V_B != H_B`. The local view does not contain hidden commits before the promotion boundary `G`, so any rewrite that is non-fast-forward relative to commits filtered out before `G` is refused with `Code::FastForward`. The gateway cannot reconstruct hidden parents safely.

The write still uses `--force-with-lease=refs/heads/<B>:<H_B>`, never `--force` and never a `+` refspec. Read-back follows the bounded #89/#91 decision table. `g == tip`, or `tip` being an ancestor of `g` within 100 commits, is `Accepted`. If `g == H_B` read twice at least 1 s apart AND GitHub emitted an explicit refusal status line for `refs/heads/<B>`, classify `Refused`, resolved via `classify_upstream_failure` (`Code::Upstream` for branch rules/hooks, or `fetch first` only if the refusal status line explicitly indicates `non-fast-forward` / `stale info`). If `g == H_B` without an explicit upstream refusal status line (timeout, disconnect, HTTP 401/403), fail with `push outcome unknown` per #89, never a refusal. If `g != H_B` without `tip`, classify `Observed::Moved` and return `fetch first`. A pre-upload `[rejected] (stale info)` without positive read-back is also `fetch first`. In `relate`, `--shallow-since` uses the minimum of `committer_date(H_B)`, `committer_date(tip)`, and the merge-base date (or the parent of the rewritten tip when `tip` is older than `H_B`); this prevents a shallow boundary from hiding the ancestry needed to classify the result.

### 6.5 Branch creation

For `cmd.old == ZERO_ID` and `cmd.new != ZERO_ID`, authenticate the caller and require write rights somewhere in a visible source branch. Validate `<B>` and require a non-default head namespace. Enforce both branch-creation protections before writing upstream:

- **Per-caller hourly rate limit (`GITACL_BRANCH_CREATES_PER_HOUR`, default `10`)**: track branch creations per `(RepoKey, issuer, external_subject)` over a rolling one-hour window (inactive in `dev` unless explicitly set, mirroring `GITACL_PUSHES_PER_MINUTE`) and refuse excess creations with `Code::RateLimit` (`too many branch creations, retry later`).
- **Pre-creation ceiling guard under `write_lock`**: under the per-repository write lock, require `snapshot.heads.len() < GITACL_MAX_BRANCHES` before creating `<B>`. When `snapshot.heads.len() >= GITACL_MAX_BRANCHES`, refuse the creation with `Code::Branch` (`remote: git-acl: denied: refs/heads/<B>: branch: branch limit reached`), exposing no hidden branch names or exact branch count. No gateway push can therefore push the repository above `GITACL_MAX_BRANCHES` or trigger repository-wide `503` unavailability, while updates to existing branches and super-admin deletions remain operational at the ceiling.

The client is assumed to have created the branch from a visible source view `V_S` and to send `0000... <new> refs/heads/<B>`.

An orphan branch with a zero-parent root commit in a non-empty repository is always `Code::Branch`. It has no trusted `.org/` or `.permissions` base.

Resolve source branches in an isolated work repository. Fetch the default branch view first through the fast path. If `cmd.new` is not based on that view, fetch the remaining advertised visible views `V_S` in bounded work. Never borrow objects from `ReferenceRepository`. Run `index-pack --fix-thin --strict` and `is_complete` before inspecting commits.

A zero-commit creation where `cmd.new == V_S` matches an existing visible branch tip is allowed only when `acl_S.may_write_somewhere(person_S)` is true; a read-only person gets `Code::Unauthorized`. Zero-commit creation applies the exact same source tie-breaker below to resolve the unfiltered upstream source head `H_S`, and writes `H_S:refs/heads/<B>` upstream (never the Josh-filtered commit `V_S`).

For an N-commit creation, compute:

```text
rev-list --reverse --topo-order --parents <cmd.new> --not <all visible V_S>
```

The result must be a linear single-parent chain `C_1..C_n`. Every `parents.len()` must equal one. A merge is `Code::Merge`. The first parent `P` must equal the current advertised tip `V_S` of an existing visible source branch. If `P` is a strict ancestor of `V_S`, return `Code::FastForward`; this prevents forking from a commit made before the caller's write right was revoked.

When several visible branches have the exact same `V_S == P` (or `V_S == cmd.new` for zero-commit creation), tie-break as follows. If every matching branch points to the same upstream commit, use that `H`. Otherwise choose `default_branch` when it is among the matches. Otherwise fail closed with `Code::Branch` because the source is ambiguous.

For N-commit creation, validate `C_1..C_n` with `check_push` against `H_S`, verify every modified permission file remains valid and retains a super-admin, and replay onto `H_S` to produce target tip `T = replayed tip C`. For zero-commit creation, set `T = H_S` (no new commit to validate or replay). Write with create-only CAS:

```text
git push --force-with-lease=refs/heads/<B>: <T>:refs/heads/<B>
```

The empty expected OID asserts that `<B>` must not exist upstream. Bounded uncached read-back must confirm that `<B>` points to `T` (`H_S` for zero-commit creation, `C` for N-commit creation) or to a descendant of `T`. If a hidden `<B>` already exists, the create-only CAS can fail with `fast-forward` or `fetch first`. This residual branch-name existence oracle is unavoidable because all heads share one upstream namespace. Passive `ls-remote` and fetch never expose that branch's OID or contents.

### 6.6 Admission and write capability

`may_write_somewhere` in `push.rs` must inspect `last_branches` and cached `(RepoKey, head)` ACLs for every known branch before choosing the body size cap (`NO_WRITE_BODY_CAP`, `4 MiB`, `4 << 20`):

- It returns `true` (admitting the full `limit`) if `last_branches` is empty or unknown, if any known branch's ACL is not currently cached in memory, or if the caller has write rights on at least one known branch (fail-open only on the pre-body read cap, never on authorization).
- It returns `false` (applying the `4 MiB` `NO_WRITE_BODY_CAP`) only when `last_branches` is known, every branch has valid cached rules, and the caller has no write rights on any branch.

A developer with `read` on `main` and `write` on `feat/x` is therefore never throttled at `NO_WRITE_BODY_CAP` before the POST body is read, while final target-branch authorization remains strictly branch-local after parsing the isolated packfile. When `may_write_somewhere` returns `false` and the request exceeds `NO_WRITE_BODY_CAP` (`4 MiB`) before command parsing, the pre-body `403` refusal intentionally names `refs/heads/<default_branch>` (`refs/heads/main`, matching `push.rs`'s pre-body cutoff path) so non-writers cannot stream unbounded packs and hidden/non-default branch names are never probed pre-body. Pushes `<= 4 MiB` always proceed to command parsing and fail branch-locally per path.

## 7. Cache sizes, keys, and limits

- `server/modules/reference-repository/src/lib.rs` increases `PATH_CACHE_ENTRIES` from `2` to a value such as `64`, subject to `MAX_CACHED_PATHS_BYTES` and the existing bounded cache. `PermissionDigests` and `PermissionFiles` capacities are increased or made byte-budgeted so 200 branches do not evict the default branch immediately. Every cache entry remains keyed by a full branch head.
- `server/crates/core/src/acl_store.rs` increases `HISTORIES_KEPT` from `64` to `256`, with `chains` using the same branch-aware bound. `by_head`, `by_tree`, `views`, `histories`, and `chains` already include repository and head/tree components and must keep those components. `compute_view`, `history_at`, `chain_at`, and `moves_at` must not assume `main` when choosing a first-parent segment or composing a cut-off.
- `App::advertisements` stores branch-independent `PinnedView` values keyed by `(RepoKey, head, filter_sha256)`. Dynamic rendering adds only authorized branch refs, so cache hits cannot disclose another caller's branch set.
- `App::announced` stores issuer and external subject. Two identities with the same display `person` at different issuers cannot consume each other's announcements.
- `GITACL_MAX_BRANCHES` defaults to `200`. At `branches <= 50` the soft envelope is healthy. For `50 < branches <= GITACL_MAX_BRANCHES` (including `branches == 200`), emit `ALERT envelope`, expose counters in `/status`, and send the push notice while keeping reads, updates, and super-admin deletions operational; refuse gateway branch creations once `snapshot.heads.len() >= GITACL_MAX_BRANCHES` (`Code::Branch`, `branch limit reached`). Fail safely with `503` and `ALERT branches ceiling` only if an external upstream write pushes `branches > GITACL_MAX_BRANCHES`.
- `GITACL_BRANCH_CREATES_PER_HOUR` defaults to `10` branch creations per `(RepoKey, issuer, external_subject)` per rolling hour (`Code::RateLimit` `too many branch creations, retry later`; inactive in `dev` unless explicitly set, mirroring `GITACL_PUSHES_PER_MINUTE`).
- The #90 `GITACL_MAX_CONNECTIONS`, `GITACL_MAX_CONCURRENT_PUSHES`, `GITACL_PUSH_QUEUE_SECS`, `GITACL_HEAD_CHECK_SECS`, and `GITACL_RULES_FAIL_SECS` behavior remains unchanged unless a batch explicitly adds per-repository branch accounting.

## 8. Error and observability contract

The public error contract uses `Code::Branch`, `Code::FastForward`, `Code::Merge`, `Code::Unauthorized`, `Code::Format`, `Code::DifferentReaders`, `Code::FileTooLarge`, `Code::PushTooLarge`, `Code::Upstream`, and `Code::RateLimit`, rendered by `push_policy::Refusal`. Batch M3 updates `Code::Branch::explanation()` in `server/crates/acl/src/push_policy.rs` to replace the obsolete single-branch MVP text (`"only the main branch is accepted in the MVP"`) with the generic multi-branch fallback `"only a single valid refs/heads/<branch> command is accepted"`, and renders fixed zero-leak per-case explanations via `Refusal::with(path, Code::Branch, explanation)`:

- Non-`refs/heads/*` namespace or invalid/overlong branch name: `"only valid refs/heads/<branch> names are accepted"`
- Multiple ref commands in one push: `"only one branch command per push is accepted"`
- Deleting `default_branch`: `"the default branch cannot be deleted"`
- Orphan root commit or history with no common upstream ancestor: `"orphan history without a common ancestor is not accepted"`
- Ambiguous branch-creation source: `"source branch is ambiguous"`
- Repository at `GITACL_MAX_BRANCHES` ceiling: `"branch limit reached"`

When a push write attempt has an inconclusive read-back (#83), the gateway emits `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on <B>` (naming target branch `<B>`, so `main` keeps `... on main` and `feat/x` prints `... on feat/x`). Hidden branch names, OIDs, permission paths, and identities are excluded from errors and logs. A non-default branch deterministic failure may log the fact that a branch's rules are unavailable, but not its path or member list.

Each synchronization log records the snapshot count, old and new default heads, bytes, duration, and cause. A branch update log records branch name only after the caller is authorized for that branch. The branch count and envelope status are safe operator metrics because `/status` remains gated by super-admin status at the default branch.

## 9. Verification strategy

M1 tests cover `BranchSnapshot` parsing, all-head fetch/prune, cache capacities, `AclStore` history at a non-main head, and multi-branch v0 advertisement builders. M2 tests cover branch-local view isolation, deterministic failure isolation, announcement keying, arrival revocation, single-pair fast path, multi-want ephemeral staging, and cleanup on dropped `HoldSession`. M3 tests cover update/creation/deletion CAS races, source-tip tie-breaking, orphan and merge refusal, force-push history cut-offs, stale leases, bounded read-back, and branch-specific body admission. The complete test matrix is in [`tasks.md`](tasks.md).
