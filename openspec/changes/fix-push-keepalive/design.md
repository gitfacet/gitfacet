# Design

## Context

Git's own server already solves this problem. `git receive-pack` (`builtin/receive-pack.c`, `copy_to_sideband`) writes the 5-byte packet `0005\1` (a side-band packet on channel 1 with no content) whenever it has sent nothing for `receive.keepAlive` seconds (default 5, 0 disables), only when side-band is in use, and only once the pack is fully received. Git's documentation of `receive.keepAlive`: "After receiving the pack from the client, receive-pack may produce no output (if --quiet was specified) while processing the pack, causing some networks to drop the TCP connection. With this option set, if receive-pack does not transmit any data in this phase for receive.keepAlive seconds, it will send a short keepalive packet." The client's `send-pack` demultiplexes channel 1 into its status reader, where an empty packet is ignored. The gateway always advertises `side-band-64k`, and every `git push` over HTTP requests it.

Before this change, `receive` built the whole response only after `run_push` and the read-back of `main`: nothing reached the client in the meantime (load scenario H1: 25 s of silence).

Measured with the load suite (quick profile, upstream holding its answer to the write for 25 s, `git` 2.x client):

| | Base (pull requests #92 and #89) | This change |
|---|---|---|
| H1: longest silence seen by the client | 39.3 s (FAIL `silent-push`) | 5.0 s (PASS) |
| Same push through a TCP proxy closing connections idle for 10 s | fails after 12.3 s (`RPC failed; curl 52 Empty reply from server`) | succeeds in 41.6 s |

## Technical choices

### 1. Lazy streaming

The response stays whole whenever possible, and starts only when it has to:

1. Everything decided before the end of the body read is unchanged: 401, 404, 403, 429, 503 (push permit), 413 (size), 400, the pre-flight answer, the command checks (`branch`, push options) and their exact responses.
2. Without side-band, or with `GITACL_PUSH_KEEPALIVE_SECS=0`, the processing runs inline as before.
3. Otherwise the processing (`App::process`: `run_push` then its logs) runs in its own task (`PushTask`), which owns the push permit and the session. `receive` waits for it until `end of body read + interval`. If it finishes first, its response is built exactly as before (same status codes and bodies, including 502/503 for an error).
4. Past that point, `receive` returns HTTP 200 (`application/x-git-receive-pack-result`, `Cache-Control: no-store`) with a streamed body (`Streamed`): one keepalive at once, then one at each interval, then the final bytes, then the end of the body.

The interval starts at the end of the body read, as in Git (after the pack is received): a slow upload never gets a keepalive, and its body read keeps its own limits (30 s idle, 1 KiB/s average).

Rejected: always stream once side-band is negotiated. Every error would become an HTTP 200 with a Git status, changing every existing refusal test and the HTTP-level telemetry of fast pushes for no gain.

Rejected: progress messages on band 2 (`remote: …`) instead of empty packets. They would be printed to the user and reveal the step and the duration; the empty packet reveals nothing and is what Git sends.

### 2. Errors after the start

Once HTTP 200 is sent, an error can only be reported inside the Git status. Every response that `run_push` can produce after the start, with its rendering (`Finished::streamed`):

| Source (in `run_push`) | Response before this change | Rendering after the start |
|---|---|---|
| `current_head`, `rules_at`, `all_paths_at`, `rights_files_at` fail (`rules_failure`) | 502 `git-acl: Git server unavailable` (upstream refused the service token) or 503 `git-acl: access rules unavailable` | `ng refs/heads/main` + same line |
| `filter_at` | 403 `git-acl: no access to this repository`, 500 `git-acl: rules not compilable`, 503 `git-acl: view unavailable: contact a super-admin`, 503 `git-acl: non-linear history on main: history cutoff unsafe`, or the above | `ng refs/heads/main` + same line |
| `pinned_advertisement` | 502 or 503 as above | `ng refs/heads/main` + same line |
| any other error of `run_push` (local `git` command, temporary repositories, fetch of H) | 502 `git-acl: Git server unavailable` | `ng refs/heads/main git-acl: Git server unavailable` |
| processing task panicked | (whole handler failed: connection closed) | "push outcome unknown" status of `fix-truthful-push-outcome`; logged `push processing task failed: outcome unknown` with the workspace (never the panic's message), `push.run` recorded as `error` |
| accepted, refused (`Verdict::Refused`), unknown | 200 with its Git status | the same bytes, after the keepalives |

With `report-status` (every `git push`), the rendering is `unpack ok` then `ng refs/heads/main <line>` on band 1: git prints `! [remote rejected] HEAD -> main (<line>)` and exits with code 1. Without `report-status`, the line goes on band 3 (fatal error): git exits with code 1 too. All these errors happen before the upstream write, except the task failure, which is why only that one says "outcome unknown".

Only fixed text reaches the client: `relayable` passes the body of the error response only if it is a single line of printable ASCII of at most 200 characters starting with `git-acl: ` (every error response of the gateway); anything else becomes `git-acl: Git server unavailable`. The log line of a streamed error (`info`) carries the status code and a fixed text, never the body. No upstream or josh-proxy text is added anywhere.

An interrupted stream (client gone, gateway stopped, network cut) has no final status: git fails (`unexpected disconnect while reading sideband packet`, exit 1) and never reports success, since success requires the `ok` line.

### 3. A push lasts no longer than before

- **Deadlines.** The task runs the same code with the same limits as before (git commands 120 s, josh-proxy reads 60 s idle, read-back of `main` 10 s): the keepalive adds no wait and no retry.
- **Push permit.** Owned by the task, released when the result is known (or the task aborted), as before when the handler returned. Unit test `streamed_push_holds_its_permit_until_the_result`.
- **Client gone, before this change.** hyper drops the handler of a connection that closes while the handler is still running: the push stopped wherever it was and its permit came back at once (unit test `whole_push_is_cancelled_when_its_client_leaves`: permit back well under 2 s while the processing would have waited 5 s). If that happened during the upstream write, the local `git push` to josh-proxy was killed, josh-proxy could still complete the write on GitHub, and no log line said what happened.
- **Client gone, streamed push, before the upstream write.** hyper drops the response body; dropping `Streamed` drops the task handle (`PushTask`), which aborts the task, as before: its temporary repository is removed and its permit released (unit tests `dropped_stream_stops_the_processing`, `dropped_response_aborts_the_processing`). The `git` commands it ran are spawned with `kill_on_drop` (`gitacl_core::gitcmd`), so they end with it (from the code, not tested).
- **Client gone, streamed push, after the upstream write started** (`write_starting`, just before the `git push` to josh-proxy). The task is no longer aborted: it runs the write and the read-back of `fix-truthful-push-outcome` to their outcome within their existing limits (`GITACL_GIT_TIMEOUT_SECS`, 10 s read-back budget), holds its push permit until then, and logs `push response dropped after the upstream write started: processing continues to its outcome`, then `push finished after its response was dropped` with the workspace and the outcome (`accepted`, `refused`, `unknown`, `error`), both at `info` with fixed text. It holds the permit no longer than a client that stays connected (unit test `dropped_response_after_the_write_started_runs_to_its_outcome`). Rejected: keep aborting and only log "outcome unknown"; the write may well have been applied, and the read-back costs at most 10 s.
- **Client gone at the instant the write starts.** The task's state is one atomic value changed only by compare-and-swap (`PENDING`, `WRITING`, `CANCELLED`, `DETACHED`, `DONE`, in `push.rs`). Dropping the response moves `PENDING` to `CANCELLED` then aborts the task, or moves `WRITING` to `DETACHED` and lets it run; `write_starting` moves `PENDING` to `WRITING` and the write call is made only if it succeeded. Whichever swap comes first wins, so a write is never followed by an abort and one of the two always happens. A task that loses (`CANCELLED`) waits at that point for the abort, which takes effect there, without starting the write or recording anything. Before, the drop read a flag and the task set it, with a window between the two where the task, still running, could start the write right after the abort was requested. Unit test `response_dropped_as_the_write_starts_one_side_wins` forces both orders deterministically: the task drops its own response from inside its poll.
- **Panic of the processing.** The panic is caught inside the task (not by whoever awaits its handle, who is gone once the response was dropped): `push processing task failed: outcome unknown` at `error` with the workspace, never the panic's message (it may hold text from GitHub, josh or the client; only the process's panic hook prints it to standard error, as for any panic), then the end line with `outcome="unknown"` if the response was dropped. `push.run` catches it too, so the phase is recorded as `error` instead of missing. Unit tests `detached_task_panic_is_logged_and_releases_its_permit`, `streamed_push_panic_is_counted_as_an_error`.
- **Connection limit.** `GITACL_MAX_CONNECTIONS` counts a request until its handler returns, as for a clone: a streamed push frees its slot when the response starts. Its resources stay bounded by the push permit (`GITACL_MAX_CONCURRENT_PUSHES`), which it holds until its result.
- **Shutdown** (`fix-graceful-shutdown-and-push-admission`). A streamed push is a request in flight: keepalives continue during the drain, the push ends normally if it finishes within `GITACL_DRAIN_SECS`, otherwise the stream is cut at the deadline and git fails. Unit test `shutdown_drain_keeps_sending_keepalives_then_cuts`. A push left running without a connection holds a push permit: `serve` also waits for every permit to come back, inside the same bounded drain (`drain_bounded`), so the deadline still ends everything and the process exits.

### 4. Telemetry

The task re-enters the request's telemetry context (`telemetry::carry`), so `push.run` and `push.replay` are recorded as before. `push.receive` normally ends with the handler; for a streamed push it is recorded when the final bytes are sent (`Deferred` extension, `timed_response`), or `aborted` if the response is dropped first. The request's outcome comes from the status (`ok` for 200) except for an error reported in the Git status, which keeps the outcome of the error's own status (`error` for 5xx, `refused` for 403), while `http.status_class` stays `2xx`. A failed processing task (panic, cancellation: `Finished::Failed`) answers "push outcome unknown" and is counted as `error` on the request and on `push.receive`, streamed or not. Unit tests `streamed_push_telemetry_keeps_its_outcome`, `errors_after_the_start_are_failed_git_statuses`.

### 5. Setting and the 10 s guarantee

`GITACL_PUSH_KEEPALIVE_SECS`, default 5 as in Git; 0 disables (the behaviour before this change); at most 3600. The client-visible guarantee stays the one of `load-robustness` "Push keepalive" (`add-load-robustness-requirements`): data at least every 10 s. This change's requirement is named "Push keepalive interval" so that the two do not collide once archived; it states the default and the setting, and that any value from 1 to 10 meets the guarantee. Load scenario H1 checks at most 7 s of silence: with the default, a packet every 5 s plus scheduling margin, while a single packet in the middle of the 25 s hold (which a 10 s limit could let through) fails it. Task 3.8 of `add-load-robustness-requirements` is checked.

### 6. Requirements that impose an HTTP code

Searching `openspec/specs/` for "HTTP 5", "HTTP 4" and "HTTP code". Concerned (an error that can be decided after the pushed content is read, in `run_push`); each is met by the general requirement "HTTP code of an error decided after the push body" once the response has started, and keeps its HTTP code before:

| Capability | Requirement | Code |
|---|---|---|
| `vue-filtree` | Linear history required for the cut | 503 |
| `vue-filtree` | Empty view | 403 |
| `vue-filtree` | View impossible to compute or to serve | 503 |
| `resolution-droits` | Rights on .org (empty view, by reference to `vue-filtree`) | 403 |
| `format-permissions` | Invalid permission files at the head of main | 503 |
| `image-deployable` | Configuration error versus network outage (network outage part) | 503 |
| `image-deployable` | Emergency procedure on the upstream repository (scenario "invalid permission file at the head") | 503 |
| `banc-e2e` | Double oracle (client side: the HTTP code on refusal) | 401, 403, 404, 503 |

Not concerned, decided before the body is read or on other routes: `identite` (401, 403, 503 of identification), `cli` (401), `vue-filtree` "single address" (404), `controle-push` Git LFS (404 on the LFS routes), `image-deployable` readiness and probe routes (`/ready`, `/healthz`, 404 routes). None of these requirements is modified, to avoid conflicts with the open changes of pull requests #92, #89 and #90.

## Limits

- A push whose upstream write takes longer than a host's own total request limit (not idle limit) still fails; the keepalive only defeats idle cuts.
- A proxy that buffers the whole response before forwarding it gains nothing from the keepalive.
- The client sees a push-time error as a rejected ref instead of an HTTP error; the message and the exit code are the same.
