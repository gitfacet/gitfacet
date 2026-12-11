# Tasks

Each batch is one pull request with its own change (or the matching part of this one), and removes from `tests/e2e/load/known-failures.tsv` (#87) the lines of the scenarios it turns green. Sizes: small ≤ 1 day, medium 2-3 days, large 4-5 days.

**Dependency:** the test tasks and measures below (A1, B1, C1, D1, E1-E5, F1, F2, G1, I1, K1, R-RIGHTS, `known-failures.tsv`) rely on the load suite of pull request #87, still open: `tests/e2e/load/` does not exist on `main`. #87 must be merged first, or each batch carries the scenarios it needs.

## 0. Decisions

- [ ] 0.1 Maintainer settles the open decisions of `design.md` (outage reads, push queue size and wait, batching, refusal line, SaaS, freshness check, old rights against unavailability) and the `/ready` behavior change (state of the last upstream check, up to `GITACL_UPSTREAM_STALE_SECS` old)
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
- [ ] 3.2 Poller: `ls-remote` of `refs/heads/main` at most every `GITACL_UPSTREAM_POLL_SECS` (default 1), one in flight, fetch of the difference only, rewind followed with an alert
- [ ] 3.3 Served head in memory; switch only once rules, rights history and paths of the new head are loaded (decision 7); `PolicyStore::head` / `current_head` read it without network
- [ ] 3.4 `all_paths_at` and permission files from the reference repository, cached per head
- [ ] 3.5 Advertisement cache keyed by `(repository, head, filter hash)`, bounded
- [ ] 3.6 `/ready` from memory (no network call, no lock across a network call)
- [ ] 3.7a Rules load only when a permission file changed between X and X' (otherwise reuse the rules of X, extend paths and history locally, no closure possible). Rules of a new head that cannot be loaded: `GITACL_RULES_FAIL_SECS` (default 5, provisional until 3.7d) after a new upstream head X' is detected, if its rules are not loaded (failed or still loading), stop serving X: 503 for every Git operation (generic message, details for super-admins of the last valid state), `/ready` 503, `ALERT rules unavailable` without paths; resume at the first head whose rules load; test: broken `.permissions` injected upstream → 503 within 10 s, fix → service back without restart; slow load (20 s) of a head that removes a right → 503 after 5 s, never the old view
- [ ] 3.7 Outage behavior (reads at the last head within the decided limit, pushes refused `amont`, `/ready` 503 after `GITACL_UPSTREAM_STALE_SECS`)
- [ ] 3.7d Measure the rules load time of a head with changed permission files on the large profile (155,000 files, ~150 identities, 430 grants), p50 and p95, and set the default of `GITACL_RULES_FAIL_SECS` from it (open decision 7)
- [ ] 3.7b Synchronization log: one line per synchronization (cause `start`, `check`, `push`, `refusal`; heads before and after; bytes fetched; duration), no path, no token
- [ ] 3.7c Reference repository maintenance: repack and prune of unreachable objects older than one hour, under the per-repository write lock (never during a write); test: a push arrived during a maintenance waits then succeeds; ten simultaneous pushes around a due maintenance all accepted
- [ ] 3.8 Tests: A1, B1, I1 green (D1 with batch 1); new unit tests for the switch (no read ever served at a head whose rules are not loaded) and the rewind
- [ ] 3.9 Re-measure on Railway: P1 (no-op p95 < 2 s) and P3 (100 clients)

## 4. Batch R2 — josh-proxy reads the reference repository (medium, 2 days)

- [ ] 4.1 Internal read-only Git service on `127.0.0.1:GITACL_REFERENCE_PORT`: `upload-pack` only, random secret per start, never logged, 404 otherwise
- [ ] 4.2 `dist/entrypoint.sh`: `JOSH_REMOTE` to the internal service; the gateway sends the internal secret to josh-proxy; the GitHub token no longer reaches josh-proxy
- [ ] 4.3 Verify which wants josh-proxy `r26.08.28` sends for pinned addresses and serve exactly that
- [ ] 4.4 Re-run `tests/phase0/`, the security suite and `check_josh` against the new upstream
- [ ] 4.4b Setting `GITACL_REFERENCE=on|off` (all-in-one image: `on`; SaaS image: `off` by default until measured, today's GitHub path kept when `off`); test both values start and serve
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
