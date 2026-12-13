# Design

## 0. Decisions

The maintainer decisions for this change are settled. The implementation batches below remain future work unless explicitly marked as landed in [`tasks.md`](tasks.md).

- [x] **Admission and queue limits.** `GITACL_MAX_CONNECTIONS=150`, `GITACL_MAX_CONCURRENT_PUSHES=8`, and `GITACL_PUSH_QUEUE_SECS=60`. The connection ceiling counts Git requests in flight, including queued pushes. `/ready` and `/healthz` remain outside it.
- [x] **Head and readiness timeouts.** `GITACL_HEAD_CHECK_SECS=3`, `GITACL_RULES_FAIL_SECS=15`, and `GITACL_READY_CHECK_SECS=10`. A failed head check serves no stale copy.
- [x] **Envelope.** Per repository, the guaranteed envelope is at most 2 GiB packed size, 200,000 files at the head, 200 identities / 500 grants in permission files, 100 simultaneous clients, and 6 pushes per minute per repository (the existing GitHub recommendation).
- [x] **Budgets.** No-op commands complete in at most 0.6 s, 20 simultaneous reads in at most 2 s, accepted pushes have p95 at most 15 s excluding queue wait, and startup reaches ready in at most 3 min.
- [x] **Hosting topology.** Stage 1 is one vertically scaled Railway `gateway` attached to the persistent Railway Volume from #119. The volume only holds rebuildable working state and caches, so correctness never depends on persistence. Production is 100% Railway. Hetzner VMs are not part of the topology.
- [x] **Guarantee threshold.** A repository outside the envelope remains served when resources suffice, with the documented alert, operator status, and push warning. A resource shortage refuses only the affected repository.

## Context

What the code does today (`origin/main` with the PR #136 CAS baseline `fab9f61e`):

- **Head of `main`.** `App::current_head` (`server/crates/gateway/src/proxy.rs`) calls `AclStore::head` (`server/crates/core/src/acl_store.rs`), which calls `PolicyStore::head` of `policy-josh` (`server/modules/policy-josh/src/lib.rs`): a GraphQL query `rev(at: "refs/heads/main")` to josh-proxy, on every call. `advertise` (`proxy.rs`) then asks josh-proxy for the pinned advertisement (`pinned_advertisement`): two josh-proxy calls per no-op command.
- **josh-proxy r26.08.28** (`dist/Dockerfile`, launched by `dist/entrypoint.sh` with `--local`, `--remote`, `--port`, `--gc`, `--require-auth`, no `--cache-duration`): each call runs a `git fetch` then a `git ls-remote --symref HEAD` against the upstream, under a one-slot semaphore per repository (`josh-proxy/src/upstream.rs`, `fetch_upstream`; read in the josh sources for the correction plan, not re-read here).
- **Push** (`server/crates/gateway/src/push.rs`, `run_push`): checks and replay are still based on H, then the gateway invokes `--force-with-lease=refs/heads/main:<H>` through josh-proxy's unpinned address. PR #136 (`fab9f61e`, merged on `origin/main`) closes ordinary advance and rollback races at josh's ref advertisement, while josh-proxy `r26.08.28` does not forward that lease to its upstream write. A single-round-trip rollback window therefore remains until R3 writes directly to GitHub. Read-back follows the #89 decision table.
- **Rules loading** (`acl_store.rs`): per-repository loading lock, waited up to `LOADING_WAIT` = 150 s, then 503 "access rules unavailable".

### Measurements (load suite of #87, small profile, image built from `main`, this study's machine)

| Scenario | Upstream answers in 150 ms (#87, CI calibration) | Upstream answers at once (this study, `LOAD_GITHUB_LATENCY_MS=0`) |
|---|---|---|
| A1: no-op command | 2.0 s, 4 upstream operations | 0.11 s (p50), 4 upstream operations, 12 HTTP requests |
| B1: 20 concurrent no-op reads | 38.7 s, 80 operations, 31 commands/min | 1.42 s, 80 operations, 845 commands/min, at most 1 upstream request in flight |

An upstream answering at once is close to candidate (b) below without its other changes. The gain is ×18 on a single command and ×27 on throughput, but what remains is costly in the same way: josh-proxy still runs four upstream operations per command, one at a time; 20 concurrent reads still take 13 times a single read (limit of B1: 3 times). Hence the additional choices of this design: a single shared head check per action (one round trip, choice 2) and the cached advertisement, which make a no-op command reach GitHub only for that check and never reach josh-proxy.

### Head check per action (this study, bench relay at 150 ms per request)

Script against the load suite's upstream relay (`relay.py`, 150 ms injected per request) in front of a `git http-backend` upstream; it models the head check of choice 2, not the gateway itself:

| Measure | Result |
|---|---|
| Head of `main` by protocol v2 `ls-refs`, one reused HTTP connection, `GET info/refs` + `POST git-upload-pack` | 0.345 s median (10 runs) |
| Same, `POST git-upload-pack` only (capability request skipped) | 0.168 s median, 0.185 s max (10 runs) |
| `git ls-remote` process, new connection each time | 0.60-0.98 s (5 runs) |
| 20 simultaneous actions arriving together with no check in flight (3 rounds; best-case single-wave sharing, not the arrival-while-in-flight second-check case) | 1 check, 1 upstream request, slowest action 0.17-0.19 s |

Whether GitHub answers a `POST git-upload-pack` with `ls-refs` without the preceding `GET info/refs` is to verify against GitHub (task 3.2b); otherwise the check costs two round trips. Furthermore, when actions arrive while a check is already in flight, the settled choice-2 rule starts a second sequential shared check after the first finishes (2 checks total, ~0.34-0.70 s at 150 ms/request, still well within the 2 s budget; verified by task 3.8 in R1).

### View tip when an invisible folder changes (scenario V1, run locally, not committed)

This experiment supports two key conclusions of this design (the second of two pushes on folders invisible to each other is accepted; the view-tip test of a push is exact). It was run by hand on this study's machine and is **not reproducible as is**: no committed script runs it. Batch R3 turns it into a committed end-to-end test (`tasks.md` 5.11).

In the small dataset, u01 owns `f-000/` (read by u02) and u02 owns `f-001/` (read by u03); u01 does not see `f-001/`.

1. u02 pushes in `f-001/`: the head of `main` moves from H1 to H2. The tip of u01's view is **unchanged** (`21416a1f…` before and after); the tips of u02's and u03's views changed.
2. u01 then pushes a commit made on its clone of H1, without fetching: **accepted** in 1.85 s, and its parent upstream is H2.
3. u02 then pushes a commit made before u01's push (u02 reads `f-000/`): **refused** in 0.15 s by its own git client (`! [rejected] (fetch first)`), since the advertised tip of its view moved.

So the tip of a view moves only when the view's content or history changes (josh-proxy drops the commits that do not change the filtered tree), and the gateway's existing sequential behavior is already GitHub's. The defect of #82 is the concurrent case only: H is read at the start of a push and the write is pinned on it 80-130 s later.

## Constraints (decisions already made by the maintainer)

1. **GitHub stays the reference.** A push is confirmed to the client only after GitHub accepted it. The local copy lives in `<GITACL_REFERENCE_DIR>/<tenant>.git` (mode `0700`: defaulting to `<GITACL_STATE_DIR>/reference/<tenant>.git` in stateless OSS, or `/cache/reference/<tenant>.git` on the encrypted-at-rest Railway Volume mounted at `/cache` in SaaS, separate from `/cache/josh` and ephemeral `GITACL_STATE_DIR=/tmp/git-acl`): warm files retained on the Volume across restarts may shorten startup, provided every startup strictly re-synchronizes and resets refs against GitHub (rebuilding from scratch if missing, empty, or invalid) before serving. On any difference, GitHub wins.
2. **The intermediate object is a local repository held by the gateway.** Reads are served from it (after the head check of constraint 6); pushes are rebuilt on it.
3. **Conditional write.** The gateway writes to GitHub asking that the previous value of `main` be the one it has in cache; on refusal it fetches only the difference, updates its copy, then applies constraint 5. Never again a download of the whole repository per push.
4. **Keepalive during a push** (progress packets every 5 s, like `receive.keepAlive`) is a separate change (#85); this design must stay compatible.
5. **Concurrent pushes aligned on GitHub.** Immediate refusal if the branch moved, with Git's standard "fetch first" status; the client runs `pull --rebase`. The gateway never rebases the author's work and never retries a write.
6. **Head check on every action** (replaces the earlier "check at most every 1 s"). For every new action, read or push, the gateway asks GitHub for the identifier of the head of `main` and compares it with its copy. Equal: the action is served from the copy at that head. Different: the gateway fetches the missing commits, loads the rules if a permission file changed, then serves the action at the new head. **GitHub unavailable:** no retry and no old version served; the action is refused within the head-check timeout (503, fixed message).
7. **One operation, one commit.** Every operation made from josh-proxy is tied to one precise commit X of `main`, and the rights are computed at that same X. The content served (read) or the base of the rebuilt commit (push) is that X; rights computed at X are never applied to content or a base X'. A write to GitHub is accepted only if `main` is still exactly X, with an explicit expected value equal to the X of the rights (protocol equivalent of `--force-with-lease=refs/heads/main:<X>`, without forcing), not the value GitHub advertises at push time nor the fast-forward check alone. A refusal by GitHub voids the rights decision: any later push is checked again at the new head X'. Every action is tied to the head GitHub has just announced to it; a head known to be outdated is never served. The **served head** only advances to X' once the rules of X' are loaded; the reference repository may already hold the commits of X' before that (it fetches first, then the rules are loaded from it).
8. **Push flow, one attempt.** (1) The push starts from the reference repository at X, the head checked with GitHub when the push takes the per-repository write lock (one check at that moment, choice 5 step 3), not the head announced at its arrival. (2) Rights computed at X; if the author's commit does not start from the current tip of its view at X: immediate refusal with the standard non-fast-forward status, the author runs `pull --rebase`. (3) Commit rebuilt on X, sent to GitHub with the explicit condition "`main` is X". (4) If GitHub refuses, or its advertisement at the start of the exchange shows another head: immediate refusal with the same standard status, and the gateway updates its copy at once. One attempt, no server-side retry, no "remote moving too fast" message.
9. **Rule removal made directly on GitHub:** an action that discovers a new head whose rules must be reloaded waits for that load at most `GITACL_RULES_FAIL_SECS` (15 s, to confirm by the R1 measure), then is refused with 503; it is never served with the old rights.
10. **No batching** of several pushes into one GitHub write.
11. **The reference repository is always on**, everywhere, including the hosted multi-tenant offer: performance is guaranteed within a declared envelope, which requires serving from the local copy at all times. There is no setting to turn it off.

## PR #136 boundary and the R3 closure

PR #136 (`fab9f61e`, merged on `origin/main`) changed the current write path to use `--force-with-lease=refs/heads/main:<H>` on josh-proxy's unpinned repository address. This is the landed intermediate CAS fix. It rejects both an upstream advance and a rollback before josh-proxy applies the advertised update, and it preserves the positive read-back precedence from #89: if the replayed commit is observed at the tip or as an ancestor of the observed tip, the push is accepted.

The remaining boundary is inside josh-proxy `r26.08.28`. Its upstream write omits `--force-with-lease`, so the lease is enforced at josh-proxy's ref advertisement and leaves a single-round-trip rollback window before the upstream update. R3 removes that boundary by replaying locally and pushing directly to GitHub with the explicit lease.

## Before / After architecture

The diagrams describe the exact role of josh-proxy at each stage.

### Before: `origin/main` after PR #136

```text
Git client
    │ reads and pushes
    ▼
Gateway
    │ reads head, rules and views
    │
    ├── GraphQL and Git reads ──▶ josh-proxy r26.08.28 ──▶ GitHub
    │                              holds the GitHub token
    │
    └── push: check H, then --force-with-lease=refs/heads/main:<H>
                                  │
                                  ▼
                         unpinned josh-proxy ──▶ GitHub
                         (josh's upstream write omits the lease)

Residual #91 boundary: a rollback can fit between josh-proxy's
ref advertisement and its upstream write. R3 closes this window.
```

Reads and GraphQL still cross josh-proxy and reach GitHub. Writes check H and request a lease through the unpinned josh-proxy address. The josh-proxy token is the GitHub token.

### After: `add-local-reference-repository`

```text
Git client
    │ reads and pushes
    ▼
Gateway
    │ local bare reference repository
    │ shared ls-refs head check ───────────────────────▶ GitHub
    │ local replay and validation
    │ direct push --force-with-lease=refs/heads/main:<X> ─▶ GitHub
    │
    └── internal read-only Git service ──▶ local bare reference repository
                                             ▲
                                             │ upload-pack only
                                      josh-proxy r26.08.28

No GitHub token reaches josh-proxy. It never touches GitHub and
never receives a write. The direct gateway write closes #91's
remaining rollback window.
```

After R3, josh-proxy is solely the local history-filtering engine. The gateway owns synchronization, head checks, replay, and the conditional write.

## Candidates

| | (a) Plan of Dec 12: head held by the gateway + josh-proxy r26.12.04 with a long `--cache-duration` + separate mirror for pushes | (b) Reference repository held by the gateway, served to josh-proxy as its local upstream **[chosen]** | (c) josh as a library or `josh-filter` on the local repository, without josh-proxy |
|---|---|---|---|
| No-op command | 0.4-0.8 s (estimate of the plan); 0 GitHub call only while the cache timer runs | one head check (one round trip to GitHub), no josh-proxy call with the cached advertisement; 0.17-0.35 s measured for the check at 150 ms, plus local serving (~0.1 s measured without the cache) | similar to (b) |
| First read at a new head, incremental fetch | josh-proxy goes to GitHub (2 operations, ~1.2 s) | josh-proxy reads the local service (milliseconds: estimated, to measure) | local |
| Concurrent reads | still one slot in josh-proxy whenever it must refresh | one slot, but held briefly (milliseconds: estimated, to measure) and never for a no-op | no josh-proxy lock; filter cache to rebuild |
| Push | needs the separate mirror anyway (batch 5) | rebuilt on the reference repository; only new objects sent | same as (b) |
| Work | josh-proxy upgrade + head service + mirror: two mechanisms that both talk to GitHub | one mechanism; josh-proxy unchanged | rewrite of the read path: serving `upload-pack`, view tips, filter cache, hardening that josh-proxy provides today |
| Dependence on josh internals | high: relies on `fetch_needed` checking SHA presence only within `cache_duration` (r26.12.04); `--cache-duration` on r26.08.28 is unsafe (stale tip, false refusals) | low: only the public `--remote` option, already used by every test suite (local upstream behind a relay) | very high: josh's library API and cache are not a stable interface |
| Hardening, SEC rules | unchanged josh-proxy hardening; josh-proxy keeps the GitHub token | unchanged josh-proxy hardening; josh-proxy no longer receives the GitHub token (internal secret instead); author's push repository stays isolated (SEC-03) | phase0 and security suites (which prove josh-proxy's behavior) to rewrite |
| Disk, memory | josh cache (1.3 GiB) + mirror (1.3 GiB) | reference (1.3 GiB) + josh cache (1.3 GiB); push memory no longer 3-4 GB (estimated, to measure in R3, P2) | reference only |
| Cold start | as today (48-58 s to ready during the Dec 11 deployments; about 1 min 40 s of cut for a restart under load) | full clone into the reference (~50 s at the Dec 11 rate) then josh-proxy fills from the local service (local, estimated 10-30 s): about as today | clone only |
| Josh pool, SaaS (#68) | per-workspace cache timers | the internal service takes `/<repo>.git` paths: one `--remote` for every josh-proxy of the pool; reference per workspace, always on | pool removed |
| No durable state | yes (OSS stateless) | yes (OSS stateless; SaaS rebuildable Volume encrypted at rest, no tokens, Postgres for web control plane) | yes |

Rejected:

- **(a)** keeps josh-proxy's fetch from GitHub on the path of every first read at a new head (beyond the head check that (b) also makes), depends on a behavior of josh-proxy r26.12.04 that is internal and time-bound, requires a josh-proxy upgrade with its security re-validation, and still needs a mirror for pushes: the reference repository of (b) with an extra mechanism on top.
- **(c)** removes josh-proxy's one-slot lock, but the gain over (b) is small (in (b) the lock is held briefly, estimated at milliseconds, and never for a no-op) and the cost is a rewrite of what josh-proxy proves today in `tests/phase0/` (pinned views, refusal of unadvertised objects, history filtering). To reconsider only if the josh-proxy lock shows up in measurements after (b).
- **Reading josh-proxy's own mirror** (`$JOSH_LOCAL_DIR/mirror`) instead of keeping a reference: internal layout, `--gc` not coordinated with the gateway.
- **Writing through the GitHub API** (next section).
- **Hosting decision:** Stage 1 mounts the single encrypted-at-rest Railway Volume from #119 at `/cache`, holding `/cache/josh` (`JOSH_POOL_CACHE_DIR`) and `/cache/reference` (`GITACL_REFERENCE_DIR=/cache/reference`, `mode 0700`, outside `josh-pool`'s `/cache/josh` LRU disk-reclamation scope), while `GITACL_STATE_DIR=/tmp/git-acl` stays ephemeral for transient push repos (`SEC-03`). Retained valid objects shorten startup via incremental re-synchronization with strict ref reset against GitHub before `/ready` returns 200; losing the volume simply triggers a clean rebuild from GitHub with no correctness impact.

## Choices

### 1. Reference repository

- One bare repository per served repository, `<GITACL_REFERENCE_DIR>/<tenant>.git`, mode `0700`, owned by the unprivileged gateway process (UID 2001): defaulting to `<GITACL_STATE_DIR>/reference/<tenant>.git` in stateless OSS, and stored at `/cache/reference/<tenant>.git` (`GITACL_REFERENCE_DIR=/cache/reference`) on the `/cache` encrypted-at-rest Railway Volume in Stage 1 #119 (leaving `GITACL_STATE_DIR=/tmp/git-acl` ephemeral and separate from `/cache/josh`); initialized by a full clone/fetch from GitHub when missing/empty/invalid, or incrementally re-synchronized with strict ref reset (`+refs/heads/main` and `prune`) against GitHub at each start before `/ready` returns 200, using the upstream token (passed through the environment, never in arguments, as `Work` does today in `push.rs`).
- Holds `refs/heads/main` only (plus internal refs for objects of pending writes). Never served to clients.
- Maintenance: `git maintenance`-style repack and prune of unreachable objects older than one hour, under the per-repository write lock (choice 5), never during a write.

### 2. Head check on every action

**Permission file**, in this change: any file under `.org/` and any `.permissions` file. This set is deliberately wider than the one `format-permissions` recognizes (`.org/users.yaml`, `.org/groups/<name>.yaml` and `.permissions` outside `.org/`), so that any doubtful change triggers a reload. "A permission file changed between X and G" means `git diff --name-only X G` lists one of them.

- The gateway keeps, per repository, a **served head** X in memory: the last head of GitHub that is in the reference repository **and** whose rules, rights history and paths are loaded.
- **Check.** Every Git request that serves repository data (`info/refs`, `upload-pack`, `receive-pack`) needs **one head check** of GitHub that **started after the request arrived** (for a push's `receive-pack`, the check made when it takes the write lock, choice 5 step 3); one check is one or two HTTP requests to GitHub depending on task 3.2b. The head is read by Git protocol v2 `ls-refs` with `ref-prefix refs/heads/main`, over a kept-alive HTTPS connection with the upstream token. Not the REST API: its primary limit is 5,000 requests per hour for a user or an installation (15,000 with Enterprise Cloud), i.e. 1.4 per second, below a busy morning (https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api).
- **Sharing.** One check in flight at most per repository. An action that arrives while a check is in flight does **not** use it (that check may have been sent before a write the client already saw on GitHub, for example its own direct push); it waits for the next check, which starts as soon as the one in flight ends and serves every action that arrived meanwhile. Rejected variant: reusing the check in flight, which saves at most one round trip but can serve a head older than the client's last view of GitHub. Consequences: an action waits at most two checks; the number of checks per repository is at most one per round trip, about 3 to 6 per second at 0.17-0.35 s (measured, 150 ms per request), whatever the number of clients (1 check if all 20 arrive together before a check starts as in the bench above, or 2 sequential checks — ~0.34-0.70 s at 150 ms/request — when actions arrive while a check is already in flight; verified by task 3.8).
- **GitHub's limit** (a recommendation, not a hard limit, per repository). "Git read operations (e.g. fetches, clones): The recommended maximum limit is 15 operations per second per repository" (https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits). Counting each check as one read operation (assumption: GitHub does not say whether `ls-refs` counts), the gateway stays below 6 per second by construction, plus the fetches of new heads. The stress test of Dec 11 peaked at 100 readers in a loop (phase P3, 70 % fetch, 30 % `ls-remote`, `stress-test.md`): with sharing, that peak still gives one check per round trip, below 15 per second.
- **Same head:** the action is served from the copy at X, without josh-proxy for a no-op (cached advertisement, choice 3).
- **New head G:** fetch `refs/heads/main` from GitHub into the reference repository (negotiation sends only the difference); if a permission file changed between X and G, load the rules of G; otherwise reuse the parsed rules of X and only extend the path list and the rights history, locally. Then switch the served head to G atomically and serve the action at G. Actions arriving meanwhile wait for the same switch. If G is not a descendant of X (rewind, emergency procedure only): GitHub wins, the reference follows G, and an `ALERT upstream rewind` line is logged.
- **Rules of a new head that are slow or impossible to load** (an invalid permission file written directly on GitHub, a load error, a large repository): an action waits for the switch at most `GITACL_RULES_FAIL_SECS` in all, detection, fetch of the missing commits and rules load included (default 15 s, maintainer's bound, to confirm by measuring the rules load on the large profile, `tasks.md` 3.7d; the Dec 11 stress test measured 3 to 6 s for a change of rights to take effect), then gets HTTP 503 with a generic message (or, for a `git-receive-pack` push where `#85` keepalive has already opened HTTP 200, a failed side-band Git status carrying that generic message; details only for the super-admins of the last valid state); it is never served with the old rights. If the load failed, `/ready` answers 503 and the log carries `ALERT rules unavailable` without paths; service resumes by itself at the first head whose rules load. This stays **closed by default**, as `format-permissions` "Invalid permission files at the head of main" requires.
- **What a client sees while it waits.** A read: nothing; git waits for the HTTP answer (no progress can be sent before the advertisement, and git sets no read timeout by default), then gets its view or the 503 with its message (`remote: …` for a `text/plain` body). A push: the head check of the advertisement happens before the body is sent, so the client waits silently there too; the wait under the write lock is covered by keepalive (#85, progress every 5 s), which keeps the connection alive during the 15 s.
- **Head-check timeout.** A check has its own short bound, `GITACL_HEAD_CHECK_SECS` (default 3 s: about ten times the measured 0.17-0.35 s), connection and answer included. It does not inherit `GITACL_UPSTREAM_TIMEOUT_SECS` (60 s), which stays for fetches and writes. A GitHub that accepts the connection but never answers therefore gives a 503 in about 3 s, not 60 s.
- **GitHub unreachable** (check failed or timed out after `GITACL_HEAD_CHECK_SECS`): no retry, no old version served. Every action waiting for a check, including those that arrived while it was in flight and were waiting for the next one, is refused at once, without starting its own check; an action therefore waits at most one `GITACL_HEAD_CHECK_SECS`, not two. Each gets HTTP 503 with `Retry-After: 30` and the fixed message `git-acl: upstream unavailable, retry in 30 s` — or, for a `git-receive-pack` push where `#85` keepalive has already opened the HTTP 200 response while taking the write lock, a failed side-band Git status carrying that fixed line (never `upstream`). The check of the next action tries again.
- **Capabilities request.** The gateway speaks Git protocol v0 to clients (v2 requests are refused today in `proxy.rs`). In v0 the `GET info/refs` *is* the advertisement of the references, i.e. repository data: it needs the check, and there is no separate capabilities request to spare. A no-op `git fetch` is already a single `GET info/refs` (git sends no pack request when it has every advertised tip), so it already costs one check. If the gateway moved to protocol v2 one day, the first `GET` would only list capabilities and could skip the check (after authentication), while `ls-refs` and `fetch` would each take one: same counts as below.
- **Cost per command** (settled budgets at 150 ms per upstream request; M = measured, E = estimated):

| Command | Git requests | Head checks | Settled budget (median) | Basis |
|---|---|---|---|---|
| `git ls-remote` | 1 `GET info/refs` | 1 | ≤ 0.6 s | E: check 0.17-0.35 s (M) + local advertisement ~0.1 s |
| `git fetch`, nothing new | 1 `GET info/refs` | 1 | ≤ 0.6 s | same |
| `git fetch`, new commits already in the reference repository | 1 `GET` + 1 `POST git-upload-pack` (more for a long negotiation) | 2 | ≤ 1.2 s + transfer of the pack to the client | E: two checks + josh-proxy pack from local cache |
| First action at a new head (fetch of the new commits from GitHub, rules reload if a permission file changed) | as above | 1-2 | ≤ 3 s for a push-sized difference (TM) on top of the line above; never more than `GITACL_RULES_FAIL_SECS` (15 s), then 503 | TM; 3-6 s for a rights change to take effect today (M, Dec 11) |
| 20 simultaneous `git ls-remote` | 20 `GET` | 1 or 2 shared | ≤ 2 s in all | E from M: 1 check (0.17-0.35 s) if arriving together, or 2 sequential checks (0.34-0.70 s) if arriving while a check is in flight; verified by task 3.8 |


### 3. Reads

- `advertise`: head X of the action (choice 2), filter at X (cached by `(X, identity)` as today), advertisement of the view at `(X, filter)`: **cached by `(repository, X, filter hash)`** (immutable: same commit, same filter, same view tip), bounded in size. A no-op `ls-remote` or `fetch` therefore makes one head check on GitHub and no josh-proxy call.
- `upload`: makes its own head check (choice 2), then is served only if the rights at that head still allow it. Same head as the advertisement (`announced_head`), or a new head whose diff since the advertisement's head touches no permission file: served, josh-proxy builds the pack at the advertised view tip from its cache. A permission file changed: the view is recomputed at the new head; if a wanted object is no longer the view tip there, the request is refused with HTTP 503, `Retry-After: 1` and `git-acl: view changed, retry the command`, nothing of the old view is sent, and the client's retry gets a fresh advertisement at the new head. The rights are those of the check made at the start of the request: a head change during a long sending does not interrupt it (one operation, one commit); the next request checks again. Requests for objects by identifier are covered by the same rule: the gateway accepts no wanted identifier other than the advertised view tip (`proxy.rs`, "unadvertised object"), so no arbitrary commit can be fetched at an old head.
- `/ready`: keeps its three existing conditions (josh-proxy answering locally with its three hardened settings; with `oidc`, the issuer's discovery and keys loaded; the upstream answering with the upstream token and containing `main`), plus the reference filled and the served head's rules loaded. In **fixed-repository mode**, it answers from memory in under 1 s with the result of the last head check made by an action if less than 10 seconds old (`GITACL_READY_CHECK_SECS=10`, replacing `#92`'s 60 s fixed-repository background-refresh cache); only if stale does it join or trigger one shared check bounded by `GITACL_HEAD_CHECK_SECS` (3 s), without waiting on `GITACL_MAX_CONNECTIONS` or the push queue. In **multi-tenant mode** (SaaS, no fixed repository), normal `/ready` calls preserve `#92`'s per-probe control-plane check (`M12`: never reusing a tip-less success, with `READY_TTL=5 s` fallback only when `> 16` concurrent probes saturate `"Public probe endpoints"`). This is a consequence of choice 2, not an open decision: on an idle fixed-repository instance the probe still sees a revoked token or a missing `main` within its next call; under traffic it costs GitHub nothing.

### 4. josh-proxy's upstream: internal read-only Git service

- The gateway listens on `127.0.0.1:<GITACL_REFERENCE_PORT>` (default 18001) and serves `GET /<repo>.git/info/refs?service=git-upload-pack` and `POST /<repo>.git/git-upload-pack` from the reference repository (`git upload-pack --stateless-rpc`), and nothing else (no `receive-pack`, 404 otherwise).
- It requires a distinct per-`(workspace, repository)` random secret generated at startup and held in memory (`Authorization: Basic`), never logged. The gateway attaches that scoped secret on each request forwarded to `josh-proxy` instead of the GitHub token; `josh-proxy` (`--require-auth`) presents it only to the gateway's internal service, which verifies that the credential matches the requested `(workspace, repository)` path (`401`/`403` otherwise). In single-tenant mode this yields one secret for the sole repository; in multi-tenant mode, no credential for workspace A can ever read workspace B's reference repository. It is never sent to GitHub, and josh-proxy never holds or sees the GitHub token.
- `JOSH_REMOTE=http://127.0.0.1:18001` in `dist/entrypoint.sh` (all-in-one mode). josh-proxy itself is unchanged (`r26.08.28`, same hardening).
- To verify in batch R2: which wants josh-proxy sends for a pinned address (refs or commit IDs). GitHub serves any reachable commit; the internal service must accept the same, which concerns only josh-proxy (loopback + secret).

### 5. Push: one attempt, queued per repository, standard refusal

Flow (constraint 8), for one push:

1. **Admission** before any read (batch 1): rate limit, then a push permit (`GITACL_MAX_CONCURRENT_PUSHES`, counting pushes being processed **and** waiting). No permit left: 503 with `Retry-After` in under 1 s, body not read.
2. **Body read**, pack indexed in the first temporary repository, which stays **isolated** (no alternates, SEC-03). Keepalive (#85) starts here.
3. **Per-repository write lock**, first come first served (`tokio::sync::Mutex` is fair), waited for at most `GITACL_PUSH_QUEUE_SECS` (default 60). Everything below runs under it. **X is the head checked with GitHub once the lock is taken** (one head check at that moment, same rules as choice 2: new head fetched, rules loaded if a permission file changed, `GITACL_RULES_FAIL_SECS` bound); the head announced at the push's arrival only served its advertisement. A direct write on GitHub during the wait in the queue is therefore seen: if it touches only folders the author does not see, the push is checked and rebuilt on it and accepted. Before the write, GitHub itself checks that `main` is still X (step 6).
4. **Rights and view at X.** Rules, rights history, permission files and paths of X (paths: `git ls-tree -r --name-only X` on the reference repository, cached per X), then every check of `controle-push` at X. The old value sent by the client must equal the tip of the author's view at X, otherwise immediate refusal "fetch first" (step 8).
5. **Rebuild on X.** A replay repository borrows the objects of the first repository **and** of the reference repository (alternates), reads the tree of X locally (on 155,000 entries: under 1 s, estimated, to measure) and replays the commits with X as only parent, as `replay_on` does today (`push.rs`). No download.
6. **Conditional write, one attempt.** `git push --porcelain --force-with-lease=refs/heads/main:<X> <github> <C>:refs/heads/main` (no `+`, no `--force`), from the replay repository, with the upstream token. Only the objects reachable from C and not from X are sent.
   - *What the standard Git protocol guarantees.* Every push command carries the old value of the reference (`<old> <new> <ref>`), and the receiving side compares it with the current value before updating. By default the client takes that old value from the advertisement the server has just sent: it protects against a write between the advertisement and the update, not against a move between the rights computation and the push.
   - *What the explicit expected value adds.* With `--force-with-lease=refs/heads/main:<X>`, git compares the advertised value with X, the commit of the rights, and stops before sending anything if they differ ("stale info"); otherwise the command it sends is `<X> <C> refs/heads/main`, so the old value checked by GitHub is X itself. That GitHub applies this comparison and the update in one operation (no write can slip between them) is what `git receive-pack` does; **to test against real GitHub** in R3.
   - *Why "without forcing".* `--force-with-lease` is a forced-push mode of the git client: it lets the client send an update that is not a fast-forward. Here it never does, because C is built with X as its only parent (step 5): the update is a fast-forward, and GitHub's branch rule that forbids forced pushes accepts it. If C did not descend from X (a replay bug), the lease would still require `main` = X, but the write would remove commits; GitHub's branch rule (forced pushes forbidden on `main`, `image-deployable`) would then refuse it, which stays the last guard. The replay keeps that invariant and R3 tests it.
7. **Accepted:** `update-ref refs/heads/main C X` in the reference, rules of C loaded, served head switched to C, lock released, then the answer. The next queued push starts at C. If the rules of C cannot be loaded (for example a failure reading the reference), the push is still announced accepted to the client, since it is on GitHub, which is the reference; the served head then follows the rule "Rules of a new head that cannot be loaded" (choice 2).
8. **Refused because `main` moved** (stale info or failed update): the gateway fetches the difference, loads the rules of X' and switches the served head **before** answering and releasing the lock; then refuses with the standard status (below). No second attempt, no rebase by the gateway. If the fetch fails, the refusal is `upstream` instead. If the rules of X' cannot be loaded, the refusal is still "fetch first", and the served head follows the rule of choice 2.
9. **Result read back after every write attempt**, succeeded, failed or interrupted (`controle-push` "Push result read back from the upstream repository"). The decision table is the final one of batch 2 (pull request #89, `fix-truthful-push-outcome`, head `18d3d65d`), kept line for line; H there is X here (the base of the checks), C the written commit, G the head read back:

   | Write | G read back | Outcome |
   |---|---|---|
   | ok or failed | C, or a descendant of C (another push landed right after) | accepted |
   | failed, local git `[rejected] (stale info)` before upload | any non-positive G (including ancestor X0 after a rollback, Scenario X16) | refused (`fetch first`; positive read-back C/descendant still takes precedence, matching #91 `push.rs`) |
   | failed, GitHub's status line refusing `main` | X, read twice in a row at least 1 s apart | refused, cause classified from the reason in that line only |
   | failed, no such status line (timeout, connection cut, answer lost, refusal word elsewhere in the output) | X for the whole 10 s | unknown |
   | ok | X for the whole 10 s (stale read) | unknown + alert |
   | failed | descendant of X, complete history above X without C | refused, "main moved" (`fetch first` here, see differences) |
   | ok | descendant of X without C | unknown + alert (anomaly) |
   | any (other than pre-upload `[rejected] (stale info)` above) | unreadable, older than X, more than 100 commits, unrelated, a merged branch forked below X, a wrong date | unknown |

   **Same outcome, other means.**
   - *Explicit refusal.* In #89 it needs two lines: our `git push --porcelain` status line for `refs/heads/main` is a rejection, **and** the upstream's own status line for `main` relayed by josh-proxy. Here the gateway writes directly to GitHub, so both are one and the same: the `--porcelain` line for `refs/heads/main` is GitHub's own status for `main` (`[remote rejected] (<reason>)`, or `[rejected] (stale info)` when git stopped before sending because GitHub advertised another head). When `[rejected] (stale info)` is emitted locally before sending any packfile, per `#91`'s shipped `lease_conflict` rule (`server/crates/gateway/src/push.rs` `conclude`), any non-positive read-back (including rollback to ancestor `X0`) concludes `fetch first`, while a positive read-back (`C` or descendant) still takes precedence. The cause shown comes only from the reason in parentheses of that line, never from other output.
   - *X read twice.* Kept: before concluding "refused" on G = X, the head is read twice in a row at least 1 s apart. With a direct conditional write, GitHub's status line should be enough proof, but that is not proven here (a write applied after its answer was lost is still conceivable), so the double read stays; it only costs 1 s on refusals.
   - *Reading G.* By the head check of choice 2 (started after the write, `ls-refs` on GitHub, no cache), not josh-proxy's GraphQL; repeated with #89's backoff (0.25 s doubling up to 2 s) within one 10 s deadline, each check bounded by what is left and by `GITACL_HEAD_CHECK_SECS`.
   - *Ancestry.* G is fetched into the reference repository like any new head (choice 2: only the difference, from GitHub), then the relation is read locally (`git merge-base --is-ancestor C G`; `git rev-list --count X..G` ≤ 100 as a walk limit; G older than X, unrelated, or a merged branch forked below X → unknown). Reading the ancestry in the local copy makes #89's download bounds (cut at X's date with `--shallow-since`, 100 commits checked after the fetch, 50 MiB size bound) without object here; only the 100-commit bound stays, as a limit on the walk.
   - *Service token.* `#90` keeps `#89`'s contract (and its "Failed write without an upstream status line" requirement): if GitHub answers HTTP 401 or 403 on the direct write without a status line for `main`, the outcome follows the read-back table (`push outcome unknown`, never `upstream`), while the gateway evicts/renews the service token and logs the fixed alert without relaying upstream text (normal token expiry or revocation is already caught before any write by step 2's `ls-refs` head check, which returns 503 immediately).

   **Deliberate differences with #89.** (0) Ancestry read in the local copy instead of a bounded download (bullet above). (1) The "main moved" refusal uses Git's standard `fetch first` status (constraint 5, `controle-push` "Fast-forward only") instead of `MAIN_MOVED`; same outcome (refused). (2) The row "ok, descendant of X without C" becomes impossible with a working conditional write (GitHub only applies it if `main` is X, then C, child of X, is the head); it stays as an anomaly answering unknown + alert. (3) The explicit refusal is one status line (GitHub's, read directly) instead of two (ours plus the one relayed by josh-proxy), since there is no relay any more. HTTP 401/403 service-token refusals stay aligned with `#89` (no contradiction with `#89`'s unarchived "Failed write without an upstream status line" requirement).
   **Not a new attempt.** The read-back after a write only reads the head (up to 10 s), it never sends the write again: "one attempt" (constraint 8) and "GitHub down → immediate refusal, no retry" (choice 2) apply to the write and to the checks before it, and the read-back's own outage answer is "push outcome unknown", not a refusal.

**Status returned to the client.** Two paths, read in git's source (`send-pack.c`, `transport.c`, git `master` read on Dec 11, 2026):

- *Before any upload.* The gateway's push advertisement (`receive_advertise`, `push.rs`) already sends the tip of the author's view at the served head. When it is not the client's local value, git itself refuses with `! [rejected] main -> main (fetch first)` (or `(non-fast-forward)`) and its usual advice "Updates were rejected because the remote contains work that you do not have locally…". This is the exact message of GitHub, and it is the path taken whenever the reference repository was already up to date when the client started its push.
- *After the upload* (view moved while the push was queued, or GitHub refused at step 6). A server can only answer `ng <ref> <reason>` in the push report; git then prints `! [remote rejected] main -> main (<reason>)` and **never** prints the pull advice for a server refusal (`reject_reasons` is only set for refusals decided by the client). The gateway answers HTTP 200, `unpack ok`, `ng refs/heads/main fetch first`, and one fixed side-band line `remote: git-acl: denied: refs/heads/main: fast-forward: run git pull --rebase and push again`. Nothing from GitHub is relayed. `git push` exits with 1.

**Why a queue, not a refusal, between pushes of the gateway.** With the write lock, the gateway never sends two writes based on the same X: the second push starts at the head the first one wrote, with its rules loaded. It is refused only if the author's view really changed (step 4), exactly as on GitHub. Without the queue, two pushes computed at the same X would both write expecting X, and one would be refused although nothing in its view moved. That is the situation today:

- `GITACL_MAX_CONCURRENT_PUSHES` today defaults to 2 as one process-wide semaphore (`limits.rs`, `push.rs`): no queue, a third push gets 503 `Retry-After: 15` (`PUSH_RETRY_AFTER_SECS`) at once across all repositories.
- The two admitted pushes run `run_push` in parallel, both at the head read at the start of `run_push`, with no lock between them; the second write is refused by GitHub's fast-forward rule and the client gets a refusal although its view did not change (#87, scenario E1).

Changes: Batch R3 replaces that process-wide push semaphore with a **per-repository** permit pool (default 8 permits per repository, counting waiting pushes too; a push no longer downloads the repository, so its memory is the body plus the index, no longer 3-4 GB) paired with the per-repository write lock serializing steps 4-8, so one workspace's push burst cannot exhaust another workspace's permits while `GITACL_MAX_CONNECTIONS=150` remains the instance-wide ceiling. Time under the lock: checks and replay under 1 s, GitHub write ~1-2 s, rules of C usually reused (no permission file changed) → about 2-3 s per push in front of GitHub (estimate; V1 measured 1.85 s for a whole push with a rules load, without latency). With 8 permits per repository, the last one waits at most ~20 s; `GITACL_PUSH_QUEUE_SECS` (60 s) only matters when GitHub is slow, and aborts before any upstream write with `git-acl: too many pushes queued: retry in 30 s` (HTTP 503 with `Retry-After: 30`, or a failed side-band Git status carrying that line once `#85` keepalive has started the HTTP 200 response; never `upstream`). Keepalive (#85) covers the wait: progress every 5 s from step 2. Pushes beyond 8 for a repository get the 503 of batch 1 before their body is read.

**Two pushes on folders invisible to each other.** The second one is accepted without refusal, because josh-proxy keeps the tip of a view unchanged when a commit touches only folders outside it. Proof, scenario V1 above: after u02's commit in `f-001/`, u01's view tip stays `21416a1f…`, u02's and u03's change; u01's push from a clone that never saw that commit is accepted on top of it. If the view tip changes anyway (a rights change that alters the author's filter, a visible file touched, a josh-proxy upgrade that renumbers views), the push is refused "fetch first" and `git pull` brings that new tip: the author is never stuck, since the next push starts from it.

**No client stuck.** A refusal "fetch first" is only sent once the reference is at X' and the served head switched (step 8), and the lock is held until then; a client that retries at once is therefore advertised the tip at X'. Its pull brings the new view tip if any, and its next push is checked at X'. Remaining case, the only refusal left for an unchanged view: a writer outside the gateway (another instance, emergency procedure, a robot) that writes in folders the author does not see between the head check made when the lock is taken and the conditional write (step 6), about 1-2 s. The author then gets one "fetch first" whose pull brings nothing, and the second push goes through; it repeats only if that writer writes more often than the author pushes. This is the only case the rejected loop would hide.

**Rejected alternative: bounded retry loop.** On "stale info", fetch X', recompute the rights at X' and retry while the author's view is unchanged, at most 5 attempts and 30 s, then a fixed "main is moving too fast" refusal. Its only advantage: it hides the case above (outside write in invisible folders between the check under the lock and the write). Cost: a push can hold the write lock for up to 30 s, delaying every queued push; a server-side retry; a second refusal message. Not kept (maintainer's decision).

### 6. Writing through the GitHub API: rejected

- Git database REST API (create blobs, trees, commit, then update the reference with `force: false`): each step is a content-generating request; GitHub allows "no more than 80 content-generating requests per minute and no more than 500 content-generating requests per hour" (https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api). A one-file commit at depth 3 needs ~6 requests, so ~80 pushes per hour at best, below the morning peak of the load profile (5 pushes per minute, profile P4 of the Dec 11 stress-test plan, maintainer's notes `stress-test.md`, not in this repository). The fast-forward check of the reference update is not an explicit expected value either.
- GraphQL `createCommitOnBranch` has a real expected value (`expectedHeadOid`, "The git commit oid expected at the head of the branch prior to the commit"), but "this mutation does not support specifying the author or committer of the commit" (https://docs.github.com/en/graphql/reference/commits): contrary to `controle-push` "Check before write" (author, date and message kept).
- The Git protocol needs no quota beyond GitHub's push recommendation (limits below) and sends only the new objects.

### 7. Startup, outage, restart

- **Start:** `/ready` 503 until the reference is filled, the rules of the head are loaded and josh-proxy's hardening is verified (`check_josh`, which also makes josh-proxy fill its cache from the internal service). Estimate on the Dec 11 repository: ~50 s of clone (1.31 GiB at 33 MiB/s measured from the Mac) + 10-30 s of local fill, i.e. 60-80 s. Today, measured on Dec 11 (`stress-test.md`): 48 to 58 s to ready during deployments; about 1 min 40 s of cut for a restart under load. Not measured for this design.
- **GitHub unreachable:** every action is refused within `GITACL_HEAD_CHECK_SECS` (choice 2) with HTTP 503, `Retry-After: 30` and the fixed message `git-acl: upstream unavailable, retry in 30 s` (or a failed side-band Git status carrying that fixed message once `#85` keepalive has opened HTTP 200 on a `git-receive-pack` push); no old version is served, nothing is retried by the gateway; `/ready` answers 503 from the failed check. Exception: when GitHub stops answering after a write was sent, the read-back (choice 5 step 9) ends in "push outcome unknown" (`controle-push`), not a refusal. Back to normal at the first successful check. No background polling or stale-tip grace window exists (the shared head check replaces per-call josh-proxy upstream fetches and PR #92's 60 s `/ready` cache window).
- **Restart:** in stateless OSS deployments the temporary folder is lost and the reference is rebuilt from GitHub; on the SaaS Railway Volume retained valid state is strictly re-synchronized and reset to GitHub's refs (or rebuilt from scratch if missing, empty, or invalid) before `/ready` returns 200; nothing confirmed to a client was only local.

### 8. Several instances

The conditional write is the only coordination needed: two instances behind one address each keep a reference; the loser of a race gets "stale info", fetches the difference and refuses with "fetch first" (choice 5); its author's next push goes through if its view did not change. Each instance checks GitHub's head for every action, so reads never lag GitHub beyond one round trip and a rules load. The SaaS image keeps a single gateway instance (volume), unchanged.

### 9. Josh pool and hosted offer

The internal service routes by `/<repo>.git`, so one `--remote` serves every josh-proxy of the pool. Every workspace has its reference repository, always on (constraint 11). Issue #68 (OSS image on the pool with one worker) is independent of this change.

- **Isolation between tenants:** one reference repository per workspace in its own directory `<GITACL_REFERENCE_DIR>/<tenant>.git` (`/cache/reference/<tenant>.git` on the `/cache` Railway Volume in SaaS, mode `0700`), filled and written only with that workspace's upstream token; the gateway scopes its in-memory internal secret per `(workspace, repository)` and sends it on `Authorization: Basic` through `josh-proxy` (`--require-auth`), and the internal service enforces that the presented secret belongs to the requested `/<repo>.git` path (`401`/`403` otherwise); a client never reaches a reference repository (requirement "Reference repository isolated from pushed content"). No object store is shared between workspaces (no alternates across references), and each repository/workspace gets its own `GITACL_MAX_CONCURRENT_PUSHES=8` push queue and write lock so one workspace's burst cannot 503 another workspace's pushes (within the instance-wide `GITACL_MAX_CONNECTIONS=150` ceiling).
- **Sizing per repository:** disk = reference + josh-proxy cache + push room ≈ 2 × repository size + 2 GiB (GitHub's push limit); memory per active repository: rules, rights history, path lists and caches, to measure (estimate ≤ 1 GiB at the large profile).
- **No room for a new repository:** before filling a reference, the gateway checks free disk against the sizing above; if it does not fit, that repository is not activated: its requests get 503 with a fixed message `git-acl: instance capacity reached for this repository`, the log carries `ALERT capacity` with the needed and free sizes, and the repositories already served are not affected. The same applies to memory: if the instance cannot hold the rules and caches of one more repository, that repository is refused at the resource threshold (choice 10), never served by evicting another workspace's data.

**Rejected by the maintainer: reference repository as an option** (`GITACL_REFERENCE=on|off`, with today's GitHub path when off). Reason: performance must be guaranteed within limits, which requires serving from the local copy at all times; two modes would also double the tests.

### 10. Performance envelope and budgets

The budgets below are guaranteed only within the declared envelope; outside it the behavior is explicit (next paragraph), never a silent slowdown. Values are settled by section 0. Task 3.10 measures them against the envelope; it does not reopen the defaults. M = measured, E = estimated, TM = to measure.

| Envelope (per repository, per instance) | Settled value | Basis |
|---|---|---|
| Repository size (packed) | ≤ 2 GiB | E; Dec 11 repository 1.31 GiB (M, stress test) |
| Files at the head | ≤ 200,000 | E; 155,000 (M, stress test) |
| Identities / grants in permission files | ≤ 200 / ≤ 500 | E; ~150 / 430 (M, stress test) |
| Simultaneous clients per instance | ≤ 100; ceiling `GITACL_MAX_CONNECTIONS` counted in Git requests in flight, default 150 (100 clients + 8 pushes + margin), `/ready` and `/healthz` outside it | E; 100 readers in the stress test plan, phase P3 (M on today's code, TM on this design) |
| Pushes per repository | ≤ 6 per minute; beyond (for identities within their retained per-identity 6/min limit in `limits.rs`), pushes still go through the per-repository queue (`GITACL_MAX_CONCURRENT_PUSHES=8` per repository, 60 s wait) and are written with `ALERT envelope`; 503 with `Retry-After` only if that repository's queue overflows (> 8 in flight/queued or wait > `GITACL_PUSH_QUEUE_SECS=60`, or instance-wide `GITACL_MAX_CONNECTIONS=150` exceeded) | GitHub recommendation (cited); queue E; batch 1 keeps its per-identity rate limit (`GITACL_PUSHES_PER_MINUTE=6`, `limits.rs`) |
| Repositories per instance | all-in-one: 1; hosted: as many as disk and memory allow | E |
| Disk per repository | 2 × size + 2 GiB (≈ 4.6 GiB for 1.3 GiB) | E |
| Memory per repository | ≤ 1 GiB | TM |

| Budget inside the envelope | Settled value | Basis |
|---|---|---|
| No-op command (head check + cached advertisement) | ≤ 0.6 s | E from M head check 0.17-0.35 s |
| 20 simultaneous no-op reads | ≤ 2 s | E from M (1-2 shared checks: 0.17-0.70 s) |
| 100 simultaneous clients | p95 ≤ 2 s per no-op command, no error | TM |
| Push (accepted), excluding the wait in the queue | p95 ≤ 15 s | TM; 1.85 s M without latency (V1) |
| Right removal made directly on GitHub | effective for the next action, or 503 within 15 s | maintainer's bound; load time TM |
| Start (repository at the envelope limit) | ready ≤ 3 min | E: clone ~50 s (M, 33 MiB/s from the Mac) + local fill; today 48-58 s to ready during deployments, ~1 min 40 s for a restart under load (M, Dec 11, `stress-test.md`) |

**Outside the envelope: two thresholds, one behavior** (same text in `reference-repository` "Resource threshold" and "Guarantee threshold", and in tasks 3.7e and 3.11).

1. **Resource threshold**: the instance lacks the disk (2 × size + 2 GiB) or the memory to hold the repository's reference copy, its rules and caches. The repository is not served: 503 with `git-acl: instance capacity reached for this repository`, `/ready` 503 in the all-in-one image, `ALERT capacity` in the log with the needed and free amounts; the other repositories keep being served. Checked at start and when a repository is activated, not while serving: a repository that grows later falls under the guarantee threshold while resources suffice; a host that runs out of memory or disk while serving is out of scope (limit below).
2. **Guarantee threshold**: the repository or its load is outside the declared envelope (size, files, identities, clients, push rhythm) while resources suffice. It is still served, the guaranteed durations no longer apply, and the overrun is flagged: `ALERT envelope` in the log with the value and the limit (at most once per hour per cause), the state readable by the operator on a new endpoint `GET /status` (`image-deployable` "Operator status": super-admins only, anyone else gets the same 404 as an unknown address; content limited to threshold states and counters, no path, file name, identity or key; listed in "Served addresses"), and on each push the fixed line `remote: git-acl: repository outside the declared envelope: durations not guaranteed`.
3. **Ceilings that protect the instance** become fast refusals: beyond the instance-wide `GITACL_MAX_CONNECTIONS` ceiling or beyond a repository's `GITACL_MAX_CONCURRENT_PUSHES` permits, 503 with `Retry-After` in under 1 s.

**Connection ceiling today and in this design.** On `origin/main`, PR #92 already routes `/ready` alongside `/healthz` outside `tower::limit::GlobalConcurrencyLimitLayer` (`lib.rs` router), while every other route shares the ceiling `GITACL_MAX_CONNECTIONS` (default 256, `limits.rs`): above the ceiling, a request **waits** for a free slot without a time limit instead of being refused. This design: (1) keeps `/ready` and `/healthz` outside the ceiling; (2) counts Git requests in flight, waiting pushes included, with a margin above the envelope's 100 clients: default 150, to confirm by task 3.10 (not 100: a client can hold a request while a push waits 60 s); (3) replaces waiting above the ceiling with immediate refusal (503 and `Retry-After` in under 1 s, load shedding).

Section 0 settles the guarantee threshold as served with warning when resources suffice.

## Limits that remain

- **Write throughput is bounded by GitHub** (a recommendation, not a hard limit). "The recommended maximum limit is 6 pushes per minute per repository" (https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits). Against the load profile P4 of the Dec 11 stress-test plan (maintainer's notes `stress-test.md`, not in this repository: real rhythm 0.5 push per minute, peak 5 per minute, burst of 20 in one minute), average use is far below, the peak is close, the burst is above. **Rejected by the maintainer: batching**, i.e. stacking the commits of several pushes waiting for the write lock into one GitHub push with a deferred confirmation; each push stays one GitHub write.
- **One vertically scaled Railway gateway** in Stage 1, attached to the persistent Railway Volume from #119; a restart still cuts service for the start duration. Hetzner VMs are excluded.
- **Disk:** two copies of the repository (reference + josh-proxy cache), about 2.6 GiB for the Dec 11 repository, instead of josh-proxy's cache plus up to two 1.3 GiB push downloads.
- **A round trip to GitHub per action.** A no-op command can no longer be faster than one round trip (0.17-0.35 s at 150 ms on the bench); GitHub unavailable means the gateway unavailable. Head checks stay below GitHub's recommended 15 Git read operations per second per repository by sharing (choice 2). Counting a head check as one read operation remains an assumption; GitHub's 15 reads per second and 6 pushes per minute are recommendations, not hard limits.
- **Memory or disk exhausted while serving** is not detected by the gateway: the resource threshold is only checked at start and at activation; the host's limits (restart on memory exhaustion) apply.
- **Rights history** (`moves_at`, `chain_at`) is read from the local reference service after R1/R2; the current `origin/main` path still obtains it through josh-proxy GraphQL until those batches land.

## Decisions recorded

The former open decisions are settled in section 0. In particular, the queue, side-band refusal line, envelope and budgets, warning behavior at the guarantee threshold, timeouts, and Railway-only topology are fixed for this change.

## Reconciled with landed pull requests

- **#89 (batch 2, `fix-truthful-push-outcome`, merged on `origin/main` as `540fa2be`)**: decision table taken over line for line in choice 5 step 9. Note: canonical `openspec/specs/controle-push/spec.md` has not yet archived `#89`; because a `MODIFIED` delta replaces the whole requirement, this change's blocks for both shared requirements ("Push result read back from the upstream repository" and "Upstream repository refusal") carry `#89`'s meaning (same names and semantics adapted to the direct write) plus their own, and task 5.0 refreshes the delta before R3 if canonical specs still differ. Differences are listed in step 9. Its added requirements "View of the written commit does not decide the push" and "Upstream refusal text not relayed" are not touched or duplicated here, avoiding duplication when archiving.
- **`saas-josh-pool` (PR #139 / ADR-014, unarchived change)**: `image-deployable` `"No durable state"` preserves its SaaS exception (single Railway Volume mounted at `/cache`, holding `/cache/josh` + `/cache/reference` via `GITACL_REFERENCE_DIR=/cache/reference` with no tokens or secrets written to it, ephemeral `GITACL_STATE_DIR=/tmp/git-acl`, Postgres for the `web` control plane, single `gateway` instance) alongside OSS statelessness. Task 5.0 reconciles all overlapping unarchived changes (`#87`, `#89`, `#92`, `fix-gateway-origin-landing`, and `saas-josh-pool`) before archiving `#90`.
- **#92 (batch 1, merged on `origin/main` as `6f18bf8`)**: already routes `/ready` outside `GlobalConcurrencyLimitLayer` (`lib.rs` router) and answers `Retry-After: 15`. In Batch R1, `#90` keeps probes outside the ceiling, switches the concurrency ceiling to fast `503` shedding (`GITACL_MAX_CONNECTIONS=150`, task 3.7f), supersedes `#92`'s fixed-repository `"Readiness answered from memory"` (`0.4 s`/`5 s`/`60 s`) and `"Readiness refresh time limit"` (`30 s`) with `GITACL_READY_CHECK_SECS=10` / `GITACL_HEAD_CHECK_SECS=3` for upstream head checks (task 3.6), while preserving `#92`'s multi-tenant per-probe control-plane check (`M12`, `READY_TTL=5 s` saturated fallback only), `"Public probe endpoints"` (16-probe cap), `"Graceful shutdown"`, and `"Host stop delay"`, and adds the push queue in Batch R3 (task 5.2). Reconciled in task 5.0 before archiving `#90`.
- **#85 (`fix-push-keepalive`, landed in PR #105 `0036ffe6` and promoted by PR #116 `53d6cb59`)**: sideband progress every 5 s is already on `origin/main` and covers pushes waiting on the R3 write lock.
- **#91 (PR #136, merged on `origin/main` as `fab9f61e`)**: intermediate CAS fix sending `--force-with-lease=refs/heads/<branch>:<H>` through unpinned `josh-proxy`; R3 closes its remaining single-round-trip rollback window inside `r26.08.28` with the direct GitHub write.

## Effect on the batches of the correction plan

| Plan of Dec 12 | Becomes |
|---|---|
| Batch 1 (shutdown order G, admission D) | unchanged, batch 1 |
| Batch 2 (truthful outcome F) | unchanged, batch 2; its read-back moves to GitHub in R3 |
| Batch 3 (head held by the gateway) | absorbed into R1 (head checked on every action instead of held) |
| Batch 4 (josh-proxy r26.12.04, long `--cache-duration`) | dropped: not needed; josh-proxy stays `r26.08.28` |
| Batch 5 (mirror, push without full download) | R3 |
| Batch 6 (keepalive H) | unchanged, separate change (#85) |
| Batch 7 (concurrent pushes) | R3 (rule of choice 5) |

Load suite (#87) per batch: R1 turns A1, B1 and I1 green (and D1 with batch 1); R2 keeps them green and adds the check that josh-proxy never calls GitHub; R3 turns C1 and the adjusted E1 green and adds E2, E3 and R-RIGHTS (see `tasks.md`).
