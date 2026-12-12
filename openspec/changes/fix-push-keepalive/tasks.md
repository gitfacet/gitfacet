# Tasks

## 1. Keepalive (#85)

- [x] 1.1 `GITACL_PUSH_KEEPALIVE_SECS` (default 5, 0 to 3600, 0 disables) in `GatewayConfig`, unit test `push_keepalive_interval`
- [x] 1.2 `receive`: processing in its own task holding the push permit and the session (`PushTask`, aborted on drop), raced against the interval from the end of the body read; inline as before without side-band or with 0
- [x] 1.3 Streamed response (`Streamed`): HTTP 200, `0005\x01` at once then at each interval, then the final bytes
- [x] 1.4 Errors after the start rendered as a failed Git status (`Finished::streamed`, `relayable`): fixed `git-acl: ` line or the fallback, band 3 without `report-status`; task failure gives "push outcome unknown"
- [x] 1.5 Telemetry: `push.run` from the task (`telemetry::carry`), `push.receive` deferred to the end of the stream (`Deferred`, `timed_response`), outcome override for an in-band error (`Carried::set_outcome`)

## 2. Tests

- [x] 2.1 Unit: pacing then final status for accepted, refused and unknown (`keepalives_pace_a_long_push_then_its_status`); Git's exact packet (`keepalive_packet_is_gits`)
- [x] 2.2 Unit: every post-start error as a failed Git status, fallback for a non-relayable body, band 3 without `report-status`, task panic (`errors_after_the_start_are_failed_git_statuses`)
- [x] 2.3 Through the router: fast push, no side-band, side-band, interval 0 (`slow_push_gets_keepalives_then_its_error_in_the_git_status`); permit held until the result (`streamed_push_holds_its_permit_until_the_result`); dropped stream stops the processing (`dropped_stream_stops_the_processing`, `dropped_response_aborts_the_processing`)
- [x] 2.4 Shutdown: keepalives during the drain, stream cut at its deadline (`shutdown_drain_keeps_sending_keepalives_then_cuts`)
- [x] 2.5 Real `git` client against keepalives then `ok`, `ng`, and a cut stream (`real_git_client_accepts_keepalives`)
- [x] 2.6 Telemetry of a streamed push (`streamed_push_telemetry_keeps_its_outcome`)
- [x] 2.7 Load scenario H1 hardened (longest silence at most 7 s, push held at least 20 s by the upstream, no error line) and removed from `tests/e2e/load/known-failures.tsv`; fails on the base without this change
- [x] 2.8 Client gone after the upstream write started: run to the outcome, logged (`dropped_response_after_the_write_started_runs_to_its_outcome`); whole push cancelled by hyper when its client leaves (`whole_push_is_cancelled_when_its_client_leaves`); drain waits for push permits
- [x] 2.9 Failed processing task counted as an error (`Finished::Failed`)
- [x] 2.10 Client gone at the instant the write starts: one atomic decision, write never called after the abort, or run to the logged outcome (`response_dropped_as_the_write_starts_one_side_wins`, deterministic: the task drops its own response mid-poll)
- [x] 2.11 Panic after the client left: fixed log lines with the workspace, no panic text, permit released (`detached_task_panic_is_logged_and_releases_its_permit`); streamed push panic counted as `error` on `push.run`, `push.receive` and the request (`streamed_push_panic_is_counted_as_an_error`)

## 3. Documentation

- [x] 3.1 `server/README.md`, `dist/railway/README.md`, `docs/observability.md`, module documentation of `push.rs`
