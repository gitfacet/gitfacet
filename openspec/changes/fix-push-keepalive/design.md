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
| processing task panicked | (whole handler failed: connection closed) | "push outcome unknown" status of `fix-truthful-push-outcome` |
| accepted, refused (`Verdict::Refused`), unknown | 200 with its Git status | the same bytes, after the keepalives |

With `report-status` (every `git push`), the rendering is `unpack ok` then `ng refs/heads/main <line>` on band 1: git prints `! [remote rejected] HEAD -> main (<line>)` and exits with code 1. Without `report-status`, the line goes on band 3 (fatal error): git exits with code 1 too. All these errors happen before the upstream write, except the task failure, which is why only that one says "outcome unknown".

Only fixed text reaches the client: `relayable` passes the body of the error response only if it is a single line of printable ASCII of at most 200 characters starting with `git-acl: ` (every error response of the gateway); anything else becomes `git-acl: Git server unavailable`. The log line of a streamed error (`info`) carries the status code and a fixed text, never the body. No upstream or josh-proxy text is added anywhere.

An interrupted stream (client gone, gateway stopped, network cut) has no final status: git fails (`unexpected disconnect while reading sideband packet`, exit 1) and never reports success, since success requires the `ok` line.

### 3. A push lasts no longer than before

- **Deadlines.** The task runs the same code with the same limits as before (git commands 120 s, josh-proxy reads 60 s idle, read-back of `main` 10 s): the keepalive adds no wait and no retry.
- **Push permit.** Owned by the task, released when the result is known (or the task aborted), as before when the handler returned. Unit test `streamed_push_holds_its_permit_until_the_result`.
- **Client gone.** hyper drops the response body when the connection closes; dropping `Streamed` aborts the task (`PushTask` drop), as hyper dropped the handler before: the running `git` commands are killed (`kill_on_drop`), the temporary repositories removed. If the upstream write already started, the outcome is the same as before when a client left mid-push: the read-back does not run, and the next fetch shows the truth. Unit tests `dropped_stream_stops_the_processing`, `dropped_response_aborts_the_processing`.
- **Connection limit.** `GITACL_MAX_CONNECTIONS` counts a request until its handler returns, as for a clone: a streamed push frees its slot when the response starts. Its resources stay bounded by the push permit (`GITACL_MAX_CONCURRENT_PUSHES`), which it holds until its result.
- **Shutdown** (`fix-graceful-shutdown-and-push-admission`). A streamed push is a request in flight: keepalives continue during the drain, the push ends normally if it finishes within `GITACL_DRAIN_SECS`, otherwise the stream is cut at the deadline and git fails. Unit test `shutdown_drain_keeps_sending_keepalives_then_cuts`.

### 4. Telemetry

The task re-enters the request's telemetry context (`telemetry::carry`), so `push.run` and `push.replay` are recorded as before. `push.receive` normally ends with the handler; for a streamed push it is recorded when the final bytes are sent (`Deferred` extension, `timed_response`), or `aborted` if the response is dropped first. The request's outcome comes from the status (`ok` for 200) except for an error reported in the Git status, which keeps the outcome of the error's own status (`error` for 5xx, `refused` for 403), while `http.status_class` stays `2xx`. Unit test `streamed_push_telemetry_keeps_its_outcome`.

### 5. Setting

`GITACL_PUSH_KEEPALIVE_SECS`, default 5 as in Git; 0 disables (the behaviour before this change); at most 3600. The `load-robustness` requirement asks for at most 10 s between data.

## Limits

- A push whose upstream write takes longer than a host's own total request limit (not idle limit) still fails; the keepalive only defeats idle cuts.
- A proxy that buffers the whole response before forwarding it gains nothing from the keepalive.
- The client sees a push-time error as a rejected ref instead of an HTTP error; the message and the exit code are the same.
