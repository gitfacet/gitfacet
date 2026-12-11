# Design

## Context

What the code does today (`main` at `40250f21`, server identical to `b19717a8`, the version stress-tested on December 11, 2026):

- **Head of `main`.** `App::current_head` (`server/crates/gateway/src/proxy.rs` l.607) calls `AclStore::head` (`server/crates/core/src/acl_store.rs` l.320), which calls `PolicyStore::head` of `policy-josh` (`server/modules/policy-josh/src/lib.rs` l.235): a GraphQL query `rev(at: "refs/heads/main")` to josh-proxy, on every call. `advertise` (`proxy.rs` l.668) then asks josh-proxy for the pinned advertisement (`pinned_advertisement`, l.700): two josh-proxy calls per no-op command.
- **josh-proxy r26.08.28** (`dist/Dockerfile` l.11, launched by `dist/entrypoint.sh` l.101 with `--local`, `--remote`, `--port`, `--gc`, `--require-auth`, no `--cache-duration`): each call runs a `git fetch` then a `git ls-remote --symref HEAD` against the upstream, under a one-slot semaphore per repository (`josh-proxy/src/upstream.rs`, `fetch_upstream`; read in the josh sources for the correction plan, not re-read here).
- **Push** (`server/crates/gateway/src/push.rs`, `run_push` l.305): head H read at l.323; rules (l.327), view filter (l.331), every upstream path by GraphQL (`all_paths_at`, l.335) and permission files (l.339) at H; author's view fetched pinned at H into a first temporary repository (l.346-370); checks (l.451); a second repository that borrows the first one's objects fetches the unfiltered tree of H from josh-proxy with `--depth=1` (l.469-486, ~1.3 GiB on the stress-tested repository); commits replayed on H (l.487); written through josh-proxy to the unfiltered address pinned on H (l.490); head read again through josh-proxy (l.501) and outcome decided from the view at the new head (l.511-534).
- **Rules loading** (`acl_store.rs`): per-repository loading lock, waited up to `LOADING_WAIT` = 150 s (l.267), then 503 "access rules unavailable".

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
| 20 simultaneous actions sharing one check (3 rounds) | 1 check, 1 upstream request, slowest action 0.17-0.19 s |

Whether GitHub answers a `POST git-upload-pack` with `ls-refs` without the preceding `GET info/refs` is to verify against GitHub (task 3.2b); otherwise the check costs two round trips.

### View tip when an invisible folder changes (scenario V1, run locally, not committed)

This experiment supports two key conclusions of this design (the second of two pushes on folders invisible to each other is accepted; the view-tip test of a push is exact). It was run by hand on this study's machine and is **not reproducible as is**: no committed script runs it. Batch R3 turns it into a committed end-to-end test (`tasks.md` 5.11).

In the small dataset, u01 owns `f-000/` (read by u02) and u02 owns `f-001/` (read by u03); u01 does not see `f-001/`.

1. u02 pushes in `f-001/`: the head of `main` moves from H1 to H2. The tip of u01's view is **unchanged** (`21416a1f…` before and after); the tips of u02's and u03's views changed.
2. u01 then pushes a commit made on its clone of H1, without fetching: **accepted** in 1.85 s, and its parent upstream is H2.
3. u02 then pushes a commit made before u01's push (u02 reads `f-000/`): **refused** in 0.15 s by its own git client (`! [rejected] (fetch first)`), since the advertised tip of its view moved.

So the tip of a view moves only when the view's content or history changes (josh-proxy drops the commits that do not change the filtered tree), and the gateway's existing sequential behavior is already GitHub's. The defect of #82 is the concurrent case only: H is read at the start of a push and the write is pinned on it 80-130 s later.

## Constraints (decisions already made by the maintainer)

1. **GitHub stays the reference.** A push is confirmed to the client only after GitHub accepted it. The local copy is disposable (rebuilt from GitHub at every start, no durable state). On any difference, GitHub wins.
2. **The intermediate object is a local repository held by the gateway.** Reads are served from it (after the head check of constraint 6); pushes are rebuilt on it.
3. **Conditional write.** The gateway writes to GitHub asking that the previous value of `main` be the one it has in cache; on refusal it fetches only the difference, updates its copy, then applies constraint 5. Never again a download of the whole repository per push.
4. **Keepalive during a push** (progress packets every 5 s, like `receive.keepAlive`) is a separate change (#85); this design must stay compatible.
5. **Concurrent pushes aligned on GitHub.** Immediate refusal if the branch moved, with Git's standard "fetch first" status; the client runs `pull --rebase`. The gateway never rebases the author's work and never retries a write.
6. **Head check on every action** (replaces the earlier "check at most every 1 s"). For every new action, read or push, the gateway asks GitHub for the identifier of the head of `main` and compares it with its copy. Equal: the action is served from the copy at that head. Different: the gateway fetches the missing commits, loads the rules if a permission file changed, then serves the action at the new head. **GitHub unavailable:** no retry and no old version served; the action is refused at once (503, fixed message).
7. **One operation, one commit.** Every operation made from josh-proxy is tied to one precise commit X of `main`, and the rights are computed at that same X. The content served (read) or the base of the rebuilt commit (push) is that X; rights computed at X are never applied to content or a base X'. A write to GitHub is accepted only if `main` is still exactly X, with an explicit expected value equal to the X of the rights (protocol equivalent of `--force-with-lease=refs/heads/main:<X>`, without forcing), not the value GitHub advertises at push time nor the fast-forward check alone. A refusal by GitHub voids the rights decision: any later push is checked again at the new head X'. Every action is tied to the head GitHub has just announced to it; a head known to be outdated is never served. The **served head** only advances to X' once the rules of X' are loaded; the reference repository may already hold the commits of X' before that (it fetches first, then the rules are loaded from it).
8. **Push flow, one attempt.** (1) The push starts from the reference repository at X, the head GitHub announced at the push's arrival (constraint 6) or the head the gateway itself wrote since. (2) Rights computed at X; if the author's commit does not start from the current tip of its view at X: immediate refusal with the standard non-fast-forward status, the author runs `pull --rebase`. (3) Commit rebuilt on X, sent to GitHub with the explicit condition "`main` is X". (4) If GitHub refuses, or its advertisement at the start of the exchange shows another head: immediate refusal with the same standard status, and the gateway updates its copy at once. One attempt, no server-side retry, no "remote moving too fast" message.
9. **Rule removal made directly on GitHub:** an action that discovers a new head whose rules must be reloaded waits for that load at most `GITACL_RULES_FAIL_SECS` (15 s, to confirm by the R1 measure), then is refused with 503; it is never served with the old rights.
10. **No batching** of several pushes into one GitHub write.
11. **The reference repository is always on**, everywhere, including the hosted multi-tenant offer: performance is guaranteed within a declared envelope, which requires serving from the local copy at all times. There is no setting to turn it off.

## Decision 7 against the current code (security finding)

Question: in `run_push`, is the head used to load the rights (a) the one the commit is rebuilt on and (b) the one required from GitHub at write time?

- **(a) Yes.** One variable `head`, read once at `push.rs` l.323, is used for the rules (l.327), the filter (l.331), the paths (l.335), the permission files (l.339), the author's view (l.346-349), the unfiltered tree fetched for the replay (l.474-486, refspec `refs/heads/_{head}`) and the replay itself (`replay_on(&head, …)`, l.487, whose first parent is `head`, l.872).
- **(b) Not strictly.** The write (l.490-491) is a plain `git push <josh address pinned on H> <tip>:refs/heads/main`. No expected value is sent: josh-proxy forwards the commit to GitHub with the old value that it reads itself at that moment, and the only guard is GitHub's fast-forward rule (phase0 scenario 18, `tests/phase0/scenarios/18-vue-epinglee.sh` l.54 and l.63, evidence "non-fast-forward"). Since the replayed commit has H as its only parent, the fast-forward check accepts it whenever `main` is H **or an ancestor of H**. Ordinary moves (any new commit, visible or hidden, including a rights removal pushed in the 80-130 s window of l.476 during the stress test) are refused, which is the safe outcome. But if `main` is moved back to an ancestor of H outside the gateway during that window (forced write, only possible through the emergency procedure with the branch rule lifted, `image-deployable` "Emergency procedure on the upstream repository"), the push is accepted on the basis of rights computed at H, and it puts back on `main` every commit between that ancestor and H, which the rewind had removed.
- Also: `receive` reads a head of its own at l.132 to decide `may_write` before reading the body (l.136-137). That decision only shortens a refusal (403 without reading the body); it never leads to a write, so it does not break decision 7, but it is a second head per push, which this design removes (one X per operation).

Finding: **the invariant is respected for every forward move of `main`, not guaranteed for a rewind of `main` to an ancestor of H.** Severity low (requires lifting the branch rule), not fixed in this change; requirement "Conditional write with an explicit expected value" (`controle-push`) and batch R3 close it.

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
| Cold start | as today (~1 min 40 s) | full clone into the reference (~50 s at the Dec 11 rate) then josh-proxy fills from the local service (local, estimated 10-30 s): about as today | clone only |
| Josh pool, SaaS (#68) | per-workspace cache timers | the internal service takes `/<repo>.git` paths: one `--remote` for every josh-proxy of the pool; reference per workspace, always on | pool removed |
| No durable state | yes | yes (temporary folder) | yes |

Rejected:

- **(a)** keeps josh-proxy's fetch from GitHub on the path of every first read at a new head (beyond the head check that (b) also makes), depends on a behavior of josh-proxy r26.12.04 that is internal and time-bound, requires a josh-proxy upgrade with its security re-validation, and still needs a mirror for pushes: the reference repository of (b) with an extra mechanism on top.
- **(c)** removes josh-proxy's one-slot lock, but the gain over (b) is small (in (b) the lock is held briefly, estimated at milliseconds, and never for a no-op) and the cost is a rewrite of what josh-proxy proves today in `tests/phase0/` (pinned views, refusal of unadvertised objects, history filtering). To reconsider only if the josh-proxy lock shows up in measurements after (b).
- **Reading josh-proxy's own mirror** (`$JOSH_LOCAL_DIR/mirror`) instead of keeping a reference: internal layout, `--gc` not coordinated with the gateway.
- **Writing through the GitHub API** (next section).
- **A persistent volume** to shorten startup: contrary to constraint 1 and to `image-deployable` "No durable state"; not needed by this design.

## Choices

### 1. Reference repository

- One bare repository per served repository, `<GITACL_STATE_DIR>/reference/<tenant>.git`, mode 0700, owned by the gateway process; created empty at start, filled by a full fetch of `refs/heads/main` from GitHub with the upstream token (passed through the environment, never in arguments, as `Work` does today in `push.rs`).
- Holds `refs/heads/main` only (plus internal refs for objects of pending writes). Never served to clients.
- Maintenance: `git maintenance`-style repack and prune of unreachable objects older than one hour, under the per-repository write lock (choice 5), never during a write.

### 2. Head check on every action

- The gateway keeps, per repository, a **served head** X in memory: the last head of GitHub that is in the reference repository **and** whose rules, rights history and paths are loaded.
- **Check.** Every new action (each Git request: `info/refs`, `upload-pack`, `receive-pack`) needs a head check of GitHub that **started after the action arrived**. The head is read by Git protocol v2 `ls-refs` with `ref-prefix refs/heads/main`, over a kept-alive HTTPS connection with the upstream token. Not the REST API: its primary limit is 5,000 requests per hour for a user or an installation (15,000 with Enterprise Cloud), i.e. 1.4 per second, below a busy morning (https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api).
- **Sharing.** One check in flight at most per repository. An action that arrives while a check is in flight does **not** use it (that check may have been sent before a write the client already saw on GitHub, for example its own direct push); it waits for the next check, which starts as soon as the one in flight ends and serves every action that arrived meanwhile. Rejected variant: reusing the check in flight, which saves at most one round trip but can serve a head older than the client's last view of GitHub. Consequences: an action waits at most two checks; the number of checks per repository is at most one per round trip, about 3 to 6 per second at 0.17-0.35 s (measured, 150 ms per request), whatever the number of clients (measured: 20 simultaneous actions, 1 check).
- **GitHub's limit.** "Git read operations (e.g. fetches, clones): The recommended maximum limit is 15 operations per second per repository" (https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits). Counting each check as one read operation (assumption: GitHub does not say whether `ls-refs` counts), the gateway stays below 6 per second by construction, plus the fetches of new heads. The stress test of Dec 11 peaked at 100 readers in a loop (phase P3, 70 % fetch, 30 % `ls-remote`, `stress-test.md`): with sharing, that peak still gives one check per round trip, below 15 per second.
- **Same head:** the action is served from the copy at X, without josh-proxy for a no-op (cached advertisement, choice 3).
- **New head G:** fetch `refs/heads/main` from GitHub into the reference repository (negotiation sends only the difference); if a permission file changed between X and G (`git diff --name-only X G` on the reference, limited to `.permissions` files and `.org/`), load the rules of G; otherwise reuse the parsed rules of X and only extend the path list and the rights history, locally. Then switch the served head to G atomically and serve the action at G. Actions arriving meanwhile wait for the same switch. If G is not a descendant of X (rewind, emergency procedure only): GitHub wins, the reference follows G, and an `ALERT upstream rewind` line is logged.
- **Rules of a new head that are slow or impossible to load** (an invalid permission file written directly on GitHub, a load error, a large repository): an action waits for the switch at most `GITACL_RULES_FAIL_SECS` (default 15 s, maintainer's bound, to confirm by measuring the rules load on the large profile, `tasks.md` 3.7d; the Dec 11 stress test measured 3 to 6 s for a change of rights to take effect), then gets 503 with a generic message (file and reason only for the super-admins of the last valid state); it is never served with the old rights. If the load failed, `/ready` answers 503 and the log carries `ALERT rules unavailable` without paths; service resumes by itself at the first head whose rules load. This stays **closed by default**, as `format-permissions` "Invalid permission files at the head of main" requires.
- **What a client sees while it waits.** A read: nothing; git waits for the HTTP answer (no progress can be sent before the advertisement, and git sets no read timeout by default), then gets its view or the 503 with its message (`remote: …` for a `text/plain` body). A push: the head check of the advertisement happens before the body is sent, so the client waits silently there too; the wait under the write lock is covered by keepalive (#85, progress every 5 s), which keeps the connection alive during the 15 s.
- **GitHub unreachable** (check failed or timed out, `GITACL_UPSTREAM_TIMEOUT_SECS`): no retry, no old version served; the action gets 503 with `Retry-After: 30` and the fixed message `git-acl: GitHub injoignable, réessayez dans 30 s`. The check of the next action tries again.
- **Cost:** a no-op command now costs one round trip to GitHub. Measured on the bench at 150 ms per request: 0.168 s with the capability request skipped, 0.345 s with it; plus local serving. Estimate for A1 (no-op command, median): 0.3-0.5 s; for B1 (20 simultaneous no-op reads): one or two shared checks plus local serving, 1-2 s. Proposed budgets for #87 at 150 ms: A1 median ≤ 0.6 s, B1 ≤ 2 s (estimates, to measure in R1).

### 3. Reads

- `advertise`: head X of the action (choice 2), filter at X (cached by `(X, identity)` as today), advertisement of the view at `(X, filter)`: **cached by `(repository, X, filter hash)`** (immutable: same commit, same filter, same view tip), bounded in size. A no-op `ls-remote` or `fetch` therefore makes one head check on GitHub and no josh-proxy call.
- `upload`: unchanged (served at the X where the wanted tip was advertised, `announced_head`); josh-proxy builds the pack from its cache, refreshed from the internal service.
- `/ready`: keeps its three existing conditions (josh-proxy answering locally with its three hardened settings; with `oidc`, the issuer's discovery and keys loaded; the upstream answering with the upstream token and containing `main`), plus the reference filled and the served head's rules loaded. It answers from memory with the result of the last head check made by an action; only if none is more recent than 10 s (`GITACL_READY_CHECK_SECS`) does it trigger one check itself, shared with actions as above and bounded by a 2 s timeout. This is a consequence of choice 2, not an open decision: on an idle instance the probe still sees a revoked token or a missing `main` within its next call; under traffic it costs GitHub nothing.

### 4. josh-proxy's upstream: internal read-only Git service

- The gateway listens on `127.0.0.1:<GITACL_REFERENCE_PORT>` (default 18001) and serves `GET /<repo>.git/info/refs?service=git-upload-pack` and `POST /<repo>.git/git-upload-pack` from the reference repository (`git upload-pack --stateless-rpc`), and nothing else (no `receive-pack`, 404 otherwise).
- It requires a random secret generated at start (`Authorization: Basic`), held in memory, never logged. The gateway sends that secret to josh-proxy instead of the GitHub token; josh-proxy (`--require-auth`) forwards it to its upstream. josh-proxy no longer holds or sees the GitHub token.
- `JOSH_REMOTE=http://127.0.0.1:18001` in `dist/entrypoint.sh` (all-in-one mode). josh-proxy itself is unchanged (`r26.08.28`, same hardening).
- To verify in batch R2: which wants josh-proxy sends for a pinned address (refs or commit IDs). GitHub serves any reachable commit; the internal service must accept the same, which concerns only josh-proxy (loopback + secret).

### 5. Push: one attempt, queued per repository, standard refusal

Flow (constraint 8), for one push:

1. **Admission** before any read (batch 1): rate limit, then a push permit (`GITACL_MAX_CONCURRENT_PUSHES`, counting pushes being processed **and** waiting). No permit left: 503 with `Retry-After` in under 1 s, body not read.
2. **Body read**, pack indexed in the first temporary repository, which stays **isolated** (no alternates, SEC-03). Keepalive (#85) starts here.
3. **Per-repository write lock**, first come first served (`tokio::sync::Mutex` is fair), waited for at most `GITACL_PUSH_QUEUE_SECS` (default 60). Everything below runs under it; X is the served head when the lock is obtained: the head GitHub announced at the push's arrival, or the head a push queued before it wrote. Before the write, GitHub itself checks that `main` is still X (step 6).
4. **Rights and view at X.** Rules, rights history, permission files and paths of X (paths: `git ls-tree -r --name-only X` on the reference repository, cached per X), then every check of `controle-push` at X. The old value sent by the client must equal the tip of the author's view at X, otherwise immediate refusal "fetch first" (step 8).
5. **Rebuild on X.** A replay repository borrows the objects of the first repository **and** of the reference repository (alternates), reads the tree of X locally (on 155,000 entries: under 1 s, estimated, to measure) and replays the commits with X as only parent, as `replay_on` does today (`push.rs` l.872). No download.
6. **Conditional write, one attempt.** `git push --porcelain --force-with-lease=refs/heads/main:<X> <github> <C>:refs/heads/main` (no `+`, no `--force`), from the replay repository, with the upstream token. Only the objects reachable from C and not from X are sent.
   - *What the standard Git protocol guarantees.* Every push command carries the old value of the reference (`<old> <new> <ref>`), and the receiving side compares it with the current value before updating. By default the client takes that old value from the advertisement the server has just sent: it protects against a write between the advertisement and the update, not against a move between the rights computation and the push.
   - *What the explicit expected value adds.* With `--force-with-lease=refs/heads/main:<X>`, git compares the advertised value with X, the commit of the rights, and stops before sending anything if they differ ("stale info"); otherwise the command it sends is `<X> <C> refs/heads/main`, so the old value checked by GitHub is X itself. That GitHub applies this comparison and the update in one operation (no write can slip between them) is what `git receive-pack` does; **to test against real GitHub** in R3.
   - *Why "without forcing".* `--force-with-lease` is a forced-push mode of the git client: it lets the client send an update that is not a fast-forward. Here it never does, because C is built with X as its only parent (step 5): the update is a fast-forward, and GitHub's branch rule that forbids forced pushes accepts it. If C did not descend from X (a replay bug), the lease would still require `main` = X, but the write would remove commits; GitHub's branch rule (forced pushes forbidden on `main`, `image-deployable`) would then refuse it, which stays the last guard. The replay keeps that invariant and R3 tests it.
7. **Accepted:** `update-ref refs/heads/main C X` in the reference, rules of C loaded, served head switched to C, lock released, then the answer. The next queued push starts at C. If the rules of C cannot be loaded (for example a failure reading the reference), the push is still announced accepted to the client, since it is on GitHub, which is the reference; the served head then follows the rule "Rules of a new head that cannot be loaded" (choice 2).
8. **Refused because `main` moved** (stale info or failed update): the gateway fetches the difference, loads the rules of X' and switches the served head **before** answering and releasing the lock; then refuses with the standard status (below). No second attempt, no rebase by the gateway. If the fetch fails, the refusal is `amont` instead. If the rules of X' cannot be loaded, the refusal is still "fetch first", and the served head follows the rule of choice 2.
9. **Result read back after every write attempt**, accepted or not (`controle-push` "Push result read back from the upstream repository", same rule as batch 2 and #87): the gateway reads the head G of `main` on GitHub (`ls-remote`) and checks in the reference repository, after fetching G, whether C is G or an ancestor of G (`git merge-base --is-ancestor C G`). C is G or an ancestor → accepted (someone may have written right after); C absent → refused (`fetch first` if G ≠ X, `amont` otherwise); G unreadable or not fetchable → "push outcome unknown" (fixed message of #87, F2), never a refusal.

**Status returned to the client.** Two paths, read in git's source (`send-pack.c` l.235-238, `transport.c` l.806-835 and l.920-940, git `master` read on Dec 11, 2026):

- *Before any upload.* The gateway's push advertisement (`receive_advertise`, `push.rs` l.67) already sends the tip of the author's view at the served head. When it is not the client's local value, git itself refuses with `! [rejected] main -> main (fetch first)` (or `(non-fast-forward)`) and its usual advice "Updates were rejected because the remote contains work that you do not have locally…". This is the exact message of GitHub, and it is the path taken whenever the reference repository was already up to date when the client started its push.
- *After the upload* (view moved while the push was queued, or GitHub refused at step 6). A server can only answer `ng <ref> <reason>` in the push report; git then prints `! [remote rejected] main -> main (<reason>)` and **never** prints the pull advice for a server refusal (`reject_reasons` is only set for refusals decided by the client). The gateway answers HTTP 200, `unpack ok`, `ng refs/heads/main fetch first`, and one fixed side-band line `remote: git-acl: refusé : refs/heads/main : avance-rapide : faites git pull --rebase puis poussez à nouveau`. Nothing from GitHub is relayed. `git push` exits with 1.

**Why a queue, not a refusal, between pushes of the gateway.** With the write lock, the gateway never sends two writes based on the same X: the second push starts at the head the first one wrote, with its rules loaded. It is refused only if the author's view really changed (step 4), exactly as on GitHub. Without the queue, two pushes computed at the same X would both write expecting X, and one would be refused although nothing in its view moved. That is the situation today:

- `GITACL_MAX_CONCURRENT_PUSHES` defaults to 2 (`limits.rs` l.30) and is taken with `try_acquire_owned` (`limits.rs` l.92, `push.rs` l.141): no queue, a third push gets 503 `Retry-After: 5` at once.
- The two admitted pushes run `run_push` in parallel, both at the head read at `push.rs` l.323, with no lock between them; the second write is refused by GitHub's fast-forward rule and the client gets a refusal although its view did not change (#87, scenario E1).

Changes: the permit counts waiting pushes too, with a default of 8 (a push no longer downloads the repository, so its memory is the body plus the index, no longer 3-4 GB); the write lock serializes steps 4-8. Time under the lock: checks and replay under 1 s, GitHub write ~1-2 s, rules of C usually reused (no permission file changed) → about 2-3 s per push in front of GitHub (estimate; V1 measured 1.85 s for a whole push with a rules load, without latency). With 8 permits, the last one waits at most ~20 s; `GITACL_PUSH_QUEUE_SECS` (60 s) only matters when GitHub is slow, and ends with `amont` "trop de pushs en attente : réessayez dans 30 s". Keepalive (#85) covers the wait: progress every 5 s from step 2. Pushes beyond 8 get the 503 of batch 1 before their body is read.

**Two pushes on folders invisible to each other.** The second one is accepted without refusal, because josh-proxy keeps the tip of a view unchanged when a commit touches only folders outside it. Proof, scenario V1 above: after u02's commit in `f-001/`, u01's view tip stays `21416a1f…`, u02's and u03's change; u01's push from a clone that never saw that commit is accepted on top of it. If the view tip changes anyway (a rights change that alters the author's filter, a visible file touched, a josh-proxy upgrade that renumbers views), the push is refused "fetch first" and `git pull` brings that new tip: the author is never stuck, since the next push starts from it.

**No client stuck.** A refusal "fetch first" is only sent once the reference is at X' and the served head switched (step 8), and the lock is held until then; a client that retries at once is therefore advertised the tip at X'. Its pull brings the new view tip if any, and its next push is checked at X'. Remaining case: a writer outside the gateway (another instance, emergency procedure, a robot) that writes in folders the author does not see between the head check of its push and the write. The author then gets one "fetch first" whose pull brings nothing, and the second push goes through; it repeats only if that writer writes more often than the author pushes. This is the only case the rejected loop would hide.

**Rejected alternative: bounded retry loop.** On "stale info", fetch X', recompute the rights at X' and retry while the author's view is unchanged, at most 5 attempts and 30 s, then a fixed "main avance trop vite" refusal. Its only advantage: it hides the case above (outside write in invisible folders between the head check and the write). Cost: a push can hold the write lock for up to 30 s, delaying every queued push; a server-side retry; a second refusal message. Not kept (maintainer's decision).

### 6. Writing through the GitHub API: rejected

- Git database REST API (create blobs, trees, commit, then update the reference with `force: false`): each step is a content-generating request; GitHub allows "no more than 80 content-generating requests per minute and no more than 500 content-generating requests per hour" (https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api). A one-file commit at depth 3 needs ~6 requests, so ~80 pushes per hour at best, below the morning peak of the load profile (5 pushes per minute, profile P4 of the Dec 11 stress-test plan, maintainer's notes `stress-test.md`, not in this repository). The fast-forward check of the reference update is not an explicit expected value either.
- GraphQL `createCommitOnBranch` has a real expected value (`expectedHeadOid`, "The git commit oid expected at the head of the branch prior to the commit"), but "this mutation does not support specifying the author or committer of the commit" (https://docs.github.com/en/graphql/reference/commits): contrary to `controle-push` "Check before write" (author, date and message kept).
- The Git protocol needs no quota beyond GitHub's push recommendation (limits below) and sends only the new objects.

### 7. Startup, outage, restart

- **Start:** `/ready` 503 until the reference is filled, the rules of the head are loaded and josh-proxy's hardening is verified (`check_josh`, which also makes josh-proxy fill its cache from the internal service). Estimate on the Dec 11 repository: ~50 s of clone (1.31 GiB at 33 MiB/s measured from the Mac) + 10-30 s of local fill: close to today's 1 min 40 s. Not measured.
- **GitHub unreachable:** every action is refused at once with 503, `Retry-After: 30` and a fixed message (choice 2); no old version is served, nothing is retried by the gateway; `/ready` answers 503 from the failed check. Back to normal at the first successful check. `GITACL_UPSTREAM_POLL_SECS`, `GITACL_UPSTREAM_STALE_SECS` and `GITACL_UPSTREAM_STALE_MAX_SECS` no longer exist.
- **Restart:** the temporary folder is lost; the reference is rebuilt from GitHub; nothing confirmed to a client was only local.

### 8. Several instances

The conditional write is the only coordination needed: two instances behind one address each keep a reference; the loser of a race gets "stale info", fetches the difference and refuses with "fetch first" (choice 5); its author's next push goes through if its view did not change. Each instance checks GitHub's head for every action, so reads never lag GitHub beyond one round trip and a rules load. The SaaS image keeps a single gateway instance (volume), unchanged.

### 9. Josh pool and hosted offer

The internal service routes by `/<repo>.git`, so one `--remote` serves every josh-proxy of the pool. Every workspace has its reference repository, always on (constraint 11). Issue #68 (OSS image on the pool with one worker) is independent of this change.

- **Isolation between tenants:** one reference repository per workspace in its own directory `<GITACL_STATE_DIR>/reference/<tenant>.git` (mode 0700), filled and written only with that workspace's upstream token; the internal service only serves `/<repo>.git` of a repository the josh-proxy request is routed for, with the per-start secret; a client never reaches a reference repository (requirement "Reference repository isolated from pushed content"). No object store is shared between workspaces (no alternates across references).
- **Sizing per repository:** disk = reference + josh-proxy cache + push room ≈ 2 × repository size + 2 GiB (GitHub's push limit); memory per active repository: rules, rights history, path lists and caches, to measure (estimate ≤ 1 GiB at the large profile).
- **No room for a new repository:** before filling a reference, the gateway checks free disk against the sizing above; if it does not fit, that repository is not activated: its requests get 503 with a fixed message `git-acl: capacité de l'instance atteinte pour ce dépôt`, the log carries `ALERT capacity` with the needed and free sizes, and the repositories already served are not affected.

**Rejected by the maintainer: reference repository as an option** (`GITACL_REFERENCE=on|off`, with today's GitHub path when off). Reason: performance must be guaranteed within limits, which requires serving from the local copy at all times; two modes would also double the tests.

### 10. Performance envelope and budgets

The budgets below are guaranteed only within the declared envelope; outside it the behavior is explicit (next paragraph), never a silent slowdown. Values are a proposal to confirm on the large profile (open decision 3). M = measured, E = estimated, TM = to measure.

| Envelope (per repository, per instance) | Proposed value | Basis |
|---|---|---|
| Repository size (packed) | ≤ 2 GiB | E; Dec 11 repository 1.31 GiB (M, stress test) |
| Files at the head | ≤ 200,000 | E; 155,000 (M, stress test) |
| Identities / grants in permission files | ≤ 200 / ≤ 500 | E; ~150 / 430 (M, stress test) |
| Simultaneous clients per instance | ≤ 100 | E; 100 readers in the stress test plan, phase P3 (M on today's code, TM on this design) |
| Pushes | ≤ 6 per minute sustained, bursts queued up to 8 | GitHub recommendation (cited); queue E |
| Repositories per instance | all-in-one: 1; hosted: as many as disk and memory allow | E |
| Disk per repository | 2 × size + 2 GiB (≈ 4.6 GiB for 1.3 GiB) | E |
| Memory per repository | ≤ 1 GiB | TM |

| Budget inside the envelope | Proposed value | Basis |
|---|---|---|
| No-op command (head check + cached advertisement) | median ≤ 0.6 s at 150 ms per upstream request (#87 suite); p95 ≤ 1 s in front of GitHub | E from M head check 0.17-0.35 s |
| 20 simultaneous no-op reads | ≤ 2 s in all at 150 ms | E from M (1 shared check) |
| 100 simultaneous clients | p95 ≤ 2 s per no-op command, no error | TM |
| Push (accepted, not queued) | p95 ≤ 15 s, memory < 4 GiB (#87 P2) | TM; 1.85 s M without latency (V1) |
| Right removal made directly on GitHub | effective for the next action, or 503 within 15 s | maintainer's bound; load time TM |
| Start (repository at the envelope limit) | ready ≤ 3 min | E: clone ~50 s (M, 33 MiB/s from the Mac) + local fill; 48-58 s start M on Dec 11 |

**Outside the envelope.** (1) At start or when a repository is activated: if its size or file count exceeds the envelope, or the disk check fails, the repository is not served (503 with a fixed message, `/ready` 503 in the all-in-one image) and the log carries `ALERT envelope` with the measured value and the limit; no attempt to serve it slowly. (2) At run time, when load exceeds the ceilings (`GITACL_MAX_CONNECTIONS`, push permits): fast refusals, 503 with `Retry-After`, in under 1 s. (3) A repository that grows past the envelope while served keeps being served and the log carries `ALERT envelope` once per hour, so the owner can act before the budgets drift; the guarantee no longer holds for it.

## Limits that remain

- **Write throughput is bounded by GitHub.** "The recommended maximum limit is 6 pushes per minute per repository" (https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits). Against the load profile P4 of the Dec 11 stress-test plan (maintainer's notes `stress-test.md`, not in this repository: real rhythm 0.5 push per minute, peak 5 per minute, burst of 20 in one minute), average use is far below, the peak is close, the burst is above. **Rejected by the maintainer: batching**, i.e. stacking the commits of several pushes waiting for the write lock into one GitHub push with a deferred confirmation; each push stays one GitHub write.
- **One gateway instance** in production (Railway); a restart still cuts service for the start duration.
- **Disk:** two copies of the repository (reference + josh-proxy cache), about 2.6 GiB for the Dec 11 repository, instead of josh-proxy's cache plus up to two 1.3 GiB push downloads.
- **A round trip to GitHub per action.** A no-op command can no longer be faster than one round trip (0.17-0.35 s at 150 ms on the bench); GitHub unavailable means the gateway unavailable. Head checks stay below GitHub's recommended 15 Git read operations per second per repository by sharing (choice 2), assuming a `ls-refs` counts as one.
- **Rights history** (`moves_at`, `chain_at`) is still computed through josh-proxy's GraphQL; it becomes local-speed but is unchanged in nature.

## Open decisions (for the maintainer)

Recommended option first. Settled by the maintainer and now constraints: head check on every action and refusal when GitHub is unavailable (6), 15 s bound for a rights reload (9), no batching (10), single push attempt (8), reference repository always on (11).

1. **Push queue:** (a) 8 pushes admitted per instance (processing and waiting), wait for the write lock at most 60 s [recommended]; (b) 4 and 30 s.
2. **Side-band line with a refusal after upload:** (a) `ng refs/heads/main fetch first` plus the fixed line with code `avance-rapide` and the `pull --rebase` advice, since git prints no advice for a server refusal [recommended]; (b) `ng refs/heads/main fetch first` alone.
3. **Envelope and budgets (choice 10):** (a) the proposed values, confirmed or adjusted after the large-profile measures of `tasks.md` 3.10 [recommended]; (b) fixed now as proposed.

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
