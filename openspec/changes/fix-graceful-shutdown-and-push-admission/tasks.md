# Tasks

## 1. Shutdown (#84)

- [x] 1.1 `GITACL_DRAIN_SECS` (default 30, 1 to 30) in `GatewayConfig`, with unit tests and a bound matching the image's host grace period
- [x] 1.2 Bounded drain in `serve` (`drain_bounded`), with unit tests (drain completes, drain bounded, server error returned)
- [x] 1.3 `dist/entrypoint.sh`: TERM to the gateway, wait for its exit, then TERM to josh-proxy (KILL 5 s later); exit with the gateway's code, a child's own exit code kept when it exits alone
- [x] 1.4 Host delay: `drainingSeconds = 40` (Railway template), `stop_grace_period: 40s` (compose), documentation in `server/README.md` and `dist/railway/README.md`
- [x] 1.5 Load scenario G1 passes: line removed from `tests/e2e/load/known-failures.tsv`
- [x] 1.6 Load scenario F2 (SIGTERM while the upstream holds its answer for 20 s) passes too, since the push now finishes within the drain: line removed; F1 (connection dropped by the upstream) stays listed for #83
- [x] 1.7 Entrypoint: signal handler from the start, KILL to josh-proxy 5 s after TERM, exit code of the gateway propagated

## 2. Push admission (#81)

- [x] 2.1 `App::admit_push` in `handle`, before josh lease, name lookup, tip and body: rate limit (keyed by issuer and subject, counted on the push request only, also checked on the push advertisement so that git prints the `rate-limit` line, 429 + `Retry-After`) then permit (503 + `Retry-After: 15`)
- [x] 2.2 Write-permission check of `receive` from the rules at the tip already in memory
- [x] 2.3 Unit tests: refusal without any tip read; rate limit checked before the permit, per identity, pre-flight not counted
- [x] 2.4 Directory checked from memory at admission (403 before limit and permit); pre-flight takes no permit, body capped at 4 bytes; unit tests `unknown_identity_never_takes_a_push_slot`, `preflight_takes_no_push_slot`, `chunked_body_never_keeps_a_declared_length`
- [x] 2.5 Pre-flight read in memory, before any working directory or git process, with a read lease on josh-proxy; unit test `preflight_creates_no_work_directory`; security test T-PUSH-09 (a member's stalled pre-flight requests do not block another member's push)

## 3. `/ready` from memory (#81)

- [x] 3.1 `readiness.rs`: decision functions and single background refresh, with unit tests
- [x] 3.2 `AclStore::cached_rules` (memory only), `last_head` records the time of each successful tip read
- [x] 3.3 Load scenario D1: `ready-slow` and `refusal-slow` gone; D1 stays listed with `reads-slow-under-push-load` only (read-path lots 3 and 4)
- [x] 3.4 Background refresh bounded at 30 s (`hung_refresh_is_recorded_as_failed_and_can_restart`); `/ready` outside `GITACL_MAX_CONNECTIONS` (`ready_is_outside_the_connection_limit`)
- [x] 3.5 At most 16 `/ready` probes wait for a refresh; saturated probes use the in-memory state (`ready_probes_are_bounded`), returning 200 for a recent healthy state and 503 for a cold or stale state; josh's pack count is reused for 1 s (`pack_count_is_reused_for_one_second`)

## 4. Verification

- [x] 4.1 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (server)
- [x] 4.2 Load suite (quick profile) three times locally, security suite once
- [ ] 4.3 After merge and deploy: set Railway "Draining seconds" if the template is not applied, then redo measure P7 of the stress test (0 request in flight failed on restart) and P4 at the peak (refusals < 1 s, `/ready` answers)
- [ ] 4.4 Update `openspec/changes/add-load-robustness-requirements/tasks.md` 3.4 and 3.7 once both changes are merged
