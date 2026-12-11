# Tasks

Each batch is one pull request with its own change (or the matching part of this one), and removes from `tests/e2e/load/known-failures.tsv` (#87) the lines of the scenarios it turns green. Sizes: small ≤ 1 day, medium 2-3 days, large 4-5 days.

**Dependency:** the test tasks and measures below (A1, B1, C1, D1, E1-E5, F1, F2, G1, I1, K1, R-RIGHTS, `known-failures.tsv`) rely on the load suite of pull request #87, still open: `tests/e2e/load/` does not exist on `main`. #87 must be merged first, or each batch carries the scenarios it needs.

## 0. Decisions

- [ ] 0.1 Maintainer settles the open decisions left in `design.md` (push queue size and wait, refusal line after upload, envelope and budget values after 3.10)
- [ ] 0.2 Reconcile with `add-load-robustness-requirements` (#87): its E1 scenario and its "Write on the checked head" delta are replaced by this change's

## 1. Batch 1 — shutdown order and fast refusals (unchanged from the correction plan; small)

- [ ] 1.1 `dist/entrypoint.sh`: stop the gateway first, wait (bounded), then josh-proxy (#84)
- [ ] 1.2 `push.rs` `receive`: push permit and rate limit before any head or rules read (#81); drop the separate head read of l.132 (one X per operation)
- [ ] 1.3 Tests: G1 green; D1 stays expected-failure until R1

## 2. Batch 2 — truthful push outcome (unchanged; small)

- [ ] 2.1 Outcome decided from the head read back after the write; "push outcome unknown" when it cannot be read (#83)
- [ ] 2.2 Tests: F1, F2 green

## 3. Batch R1 — reference repository and served head (medium-large, 3-4 days)

- [ ] 3.1 Reference repository module: bare repository per served repository in `GITACL_STATE_DIR/reference/`, full fetch at start, private mode, rebuilt at every start
- [ ] 3.2 Head check on every action: `ls-refs` of `refs/heads/main` by Git protocol v2 over a kept-alive connection with the upstream token; one check in flight per repository, an action only uses a check started after its arrival, actions arriving meanwhile share the next one; fetch of the difference only; rewind followed with an alert; remove the 150 s loading wait
- [ ] 3.2b Verify against GitHub that `POST git-upload-pack` with `ls-refs` is answered without the preceding `GET info/refs` (one round trip instead of two); measure the check from Railway to GitHub (p50, p95) and count checks per second at the P3 peak against GitHub's 15 read operations per second per repository
- [ ] 3.3 Served head in memory; switch only once rules, rights history and paths of the new head are loaded (decision 7); `current_head` returns the head of the action's check, after the switch; `PolicyStore::head` no longer asks josh-proxy by GraphQL
- [ ] 3.4 `all_paths_at` and permission files from the reference repository, cached per head
- [ ] 3.5 Advertisement cache keyed by `(repository, head, filter hash)`, bounded
- [ ] 3.6 `/ready`: three existing conditions plus reference and rules; answers from the last head check of an action if less than 10 s old, otherwise one shared check bounded by 2 s; no lock across a network call
- [ ] 3.7a Rules load only when a permission file changed between X and X' (otherwise reuse the rules of X, extend paths and history locally). An action whose check announced X' waits for the load at most `GITACL_RULES_FAIL_SECS` (default 15, to confirm by 3.7d), then 503 with a generic message (details for super-admins of the last valid state); never served at X; failed load → `/ready` 503 and `ALERT rules unavailable` without paths; resume at the first head whose rules load; tests: broken `.permissions` injected upstream → 503, fix → service back without restart; slow load (20 s) of a head that removes a right → fetch waits 15 s then 503, never the old view; push waiting for a load keeps receiving keepalive progress (with #85)
- [ ] 3.7 Outage: failed head check → every action refused at once, 503, `Retry-After: 30`, fixed message `git-acl: GitHub injoignable, réessayez dans 30 s`; no retry, no old head served; remove `GITACL_UPSTREAM_POLL_SECS`, `GITACL_UPSTREAM_STALE_SECS`, `GITACL_UPSTREAM_STALE_MAX_SECS`
- [ ] 3.7d Measure the rules load time of a head with changed permission files on the large profile (155,000 files, ~150 identities, 430 grants), p50 and p95, and confirm the 15 s default of `GITACL_RULES_FAIL_SECS` (maintainer's bound)
- [ ] 3.7b Synchronization log: one line per synchronization (cause `start`, `action`, `push`, `refusal`; heads before and after; bytes fetched; duration), no path, no token
- [ ] 3.7c Reference repository maintenance: repack and prune of unreachable objects older than one hour, under the per-repository write lock (never during a write); test: a push arrived during a maintenance waits then succeeds; ten simultaneous pushes around a due maintenance all accepted
- [ ] 3.7e Envelope checks at activation: repository size and file count against the envelope, free disk against 2 × size + 2 GiB; not served with 503 and `ALERT envelope` / `ALERT capacity` otherwise, other repositories unaffected; `ALERT envelope` hourly for a served repository that grew past it
- [ ] 3.8 Tests: A1, B1, I1 green with budgets at 150 ms per upstream request A1 median ≤ 0.6 s, B1 ≤ 2 s (estimates from the measured head check, to confirm), exactly one upstream request per action for a no-op, at most two checks for 20 simultaneous reads (D1 with batch 1); new unit tests for the switch (no read ever served at a head whose rules are not loaded) and the rewind
- [ ] 3.9 Re-measure on Railway: P1 (no-op p95 < 2 s) and P3 (100 clients)
- [ ] 3.10 Large-profile measures for the envelope (design choice 10): start time, disk and memory per repository, no-op p50/p95 with 20 and 100 clients, rules load time; publish the measured values in `design.md` and propose the final envelope and budgets
- [ ] 3.11 Envelope tests: repository above the size or file limit → not served, 503 and `ALERT envelope`; disk too small for a new repository → 503 for that repository only, `ALERT capacity`, others served; load above `GITACL_MAX_CONNECTIONS` → 503 with `Retry-After` in under 1 s; hosted offer: two workspaces, no object of one reachable from the other's reference or josh-proxy route

## 4. Batch R2 — josh-proxy reads the reference repository (medium, 2 days)

- [ ] 4.1 Internal read-only Git service on `127.0.0.1:GITACL_REFERENCE_PORT`: `upload-pack` only, random secret per start, never logged, 404 otherwise
- [ ] 4.2 `dist/entrypoint.sh`: `JOSH_REMOTE` to the internal service; the gateway sends the internal secret to josh-proxy; the GitHub token no longer reaches josh-proxy
- [ ] 4.3 Verify which wants josh-proxy `r26.08.28` sends for pinned addresses and serve exactly that
- [ ] 4.4 Re-run `tests/phase0/`, the security suite and `check_josh` against the new upstream
- [ ] 4.5 Tests: new load scenario "josh-proxy never calls the upstream" (upstream relay counter at 0 for reads after start); K1 budget kept; incremental fetch p95 < 5 s

## 5. Batch R3 — push rebuilt locally, conditional write, concurrent pushes (large, 4-5 days)

- [ ] 5.1 Replay repository borrowing the reference repository's objects; the author's push repository stays isolated (no alternates to the reference)
- [ ] 5.2 Per-repository write lock, first come first served, waited at most `GITACL_PUSH_QUEUE_SECS` (default 60); push permit counts waiting pushes, `GITACL_MAX_CONCURRENT_PUSHES` default 2 → 8; under the lock: X = served head, rights, view check, checks and replay base at X
- [ ] 5.3 Conditional write `git push --force-with-lease=refs/heads/main:<X>` from the replay repository with the upstream token (no `+`, no `--force`); only new objects sent; one attempt, no retry
- [ ] 5.4 On acceptance: reference updated, rules of C loaded, served head switched, lock released, then answer
- [ ] 5.5 On refusal because `main` moved: fetch the difference, rules of X' loaded, served head switched, **then** answer and release the lock; answer `unpack ok`, `ng refs/heads/main fetch first` and the fixed `avance-rapide` line; `amont` if the fetch fails
- [ ] 5.6 Read-back from GitHub after every write attempt, accepted or not (batch 2's rule): C is the read head or one of its ancestors → accepted; C absent → refused; head unreadable → "push outcome unknown"; accepted push whose rules of C fail to load → still announced accepted, served head per 3.7a
- [ ] 5.7 Log per push: X, C, result, time waited in the queue, bytes sent, durations per step; no path
- [ ] 5.8 Tests (load suite of #87): C1 green; **E1 adjusted**: u01 and u03 (folders invisible to each other in the small dataset) push at the same time → both accepted, no `fetch first`; **E2**: u01 and u02 at the same time, u02 reads u01's folder → the first accepted, the second refused `fetch first` in under 2 s after the first answer, then accepted after `pull --rebase`; **E3**: a commit written directly on the upstream in a folder u01 does not see, just before u01's write (relay holding the write) → u01 refused `fetch first`, its `git pull` brings nothing, its second push accepted; **E4**: head unchanged → accepted, one write to GitHub; **E5**: u02 behind its view → `! [rejected] (fetch first)` with git's advice, no pack sent
- [ ] 5.9 New load scenario R-RIGHTS (decision 7): hold the write of carole's push (relay), remove her write right directly upstream (new head X'), release: the push is refused `fetch first`, never written; her next push is refused `non-autorise`; plus a variant where `main` is moved back upstream to an ancestor of X during the hold: the write is refused
- [ ] 5.10 Queue limits: ninth push → 503 with `Retry-After` in under 1 s; upstream slowed so that the wait exceeds 60 s → `amont` refusal, nothing written
- [ ] 5.11 Committed end-to-end test for the view-tip experiment V1 of `design.md` (u02 writes `f-001/`, u01's view tip unchanged, u02's and u03's changed; u01's stale push accepted on the new head; u02's stale push refused `fetch first` before upload)
- [ ] 5.12 Test against real GitHub (test repository): `--force-with-lease=refs/heads/main:<X>` refused when `main` moved between the advertisement and the update, and with `main` rewound to an ancestor of X
- [ ] 5.13 Re-measure on Railway: P2 (push p95 < 15 s, memory < 4 GiB), P4 real rhythm and peak

## 6. Keepalive (#85, separate change)

- [ ] 6.1 Progress on the sideband every 5 s from the end of the body read until the final report; covers the wait for the write lock of R3
