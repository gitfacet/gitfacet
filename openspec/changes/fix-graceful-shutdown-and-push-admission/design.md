# Design

## Context

Measured with the load suite (`tests/e2e/run-load.sh`, quick profile, upstream latency 150 ms per request), on the head of pull request #87 then with this change:

| Scenario | Before | After |
|---|---|---|
| G1: read in flight at SIGTERM | fails after 2.1 s (josh-proxy killed) | succeeds in 12.2 s, new request refused (connection refused), exit 0 |
| D1: extra push refused | p50 7.7 s, max 10.7 s | p50 0.00 s, max 0.00 s, 503 + `Retry-After` |
| D1: `/ready` during saturation | up to 10.7 s | at most 0.41 s; 200 while a recent healthy state is known, otherwise 503 |
| D1: reads during saturation | up to 15.3 s | up to ~4 s (budget 3 s: read-path lots) |

## Technical choices

### 1. Shutdown: drain the gateway, then stop josh-proxy

`dist/entrypoint.sh` sends TERM to the gateway only, waits for it to exit, then sends TERM to josh-proxy, and KILL if it is still running 5 s later. TERM rather than INT: a background process of a non-interactive shell starts with INT ignored, so an INT sent before the gateway sets up its own signal handling would be lost and the stop would hang. Waiting calls `wait` first and checks that the child is gone afterwards: a child that has already exited no longer answers `kill -0`, but its exit code is kept until `wait` collects it (checking first lost it, and a child that died alone always gave exit code 1); a trap interrupting `wait` is handled by the same loop. The script exits with the gateway's code: 0 only if it drained and exited cleanly; 143 (killed by TERM before it set up its handling, during its startup, nothing in flight) counts as 0. When a process exits on its own, the script exits with that process's code (1 if it was 0) after stopping the other one. The signal handler is installed at the very start of the script (PID 1: a signal without a handler would be ignored); a signal received before the gateway is started stops josh-proxy if it runs and exits 0. Checked in the image's shell (busybox `sh`, Alpine) with fake programs: gateway exiting alone with 3 gives 3; josh-proxy dying alone with 5 gives 5 and the gateway is stopped; requested stop gives 0; josh-proxy ignoring TERM is killed and the stop gives 0; a stop during the gateway's startup gives 0. The gateway (`lib.rs`) uses axum's graceful shutdown (listener closed at once: new connections refused) wrapped in `drain_bounded`: once the signal is received, it waits at most `GITACL_DRAIN_SECS` for the in-flight requests, then drops them and returns `Ok` (exit 0), so a stuck request cannot delay the stop beyond the host's kill. `josh.shutdown()` (no-op for the static josh, stops the pool in the SaaS image) still runs after the drain, in the same order.

- Default 30 s: a one-commit push or a large clone fits; the host's delay must be larger (Railway `drainingSeconds = 40` in the template, Docker `stop_grace_period: 40s`). Railway's default is to kill without delay, so without the setting the fix has no effect there.
- Rejected: stop josh-proxy at the same time and let it finish its own requests. josh-proxy r26.08.28 has no drain delay option; it exits on TERM.
- Rejected: a fixed delay in the script (`sleep 30`) before TERM to josh. It slows every stop even when nothing is in flight, and is not tied to the gateway's actual drain.
- Rejected: keep serving new requests during the drain (`/ready` 503 only). The host switches traffic on deploy anyway; refusing at once gives clients a clear error to retry instead of a request cut at the kill.

### 2. Push admission before any read

`App::admit_push` runs in `handle` right after identity and tenant resolution, before the josh lease, the identity's name lookup in `.org/users.yaml` (`person`) from josh, the tip read and the body. Load scenario D1 showed why it must be that early: once the holder's write reaches the upstream, the tip moves, and the next requests wait for the rules at the new tip to load (`person` → `rules_at`); a check placed inside `receive` still took 1.4 s.

0. Directory, from memory only. Without this step, an authenticated identity absent from `.org/users.yaml` (refused 403 by `person` before reaching the permit on `main`) could take the push permit, for instance with pre-flight requests in a loop. So, before the limit and the permit: tip last read (`last_head`) and rules at that tip in the cache (`AclStore::cached_rules`); if they are there and the identity is absent (or its name belongs to another account), the same 403 as `person` (`ACCESS_DENIED`, shared function `App::name_in`), consuming nothing. If the rules are not in memory (no read since startup, or tip just moved and its rules not loaded yet), nothing is loaded here (a load would put admission back behind josh-proxy's queue, defect D): the request continues, and `person` refuses it after the josh lease as before. In that window an unknown identity can take a permit for the duration of its own request, as any member can; the next requests see the rules in memory.
1. Rate limit, keyed by workspace + issuer + subject (the authenticated identity, known before the name lookup; a name maps to exactly one subject, so the key is per person as before). Only the push request is counted: Git's `0000` pre-flight request (declared length 4, followed by the push itself) is checked but not counted, so a large push costs one slot as before. Over the limit: `429 Too Many Requests` with `Retry-After` = seconds until the oldest attempt leaves the one-minute window, and the `rate-limit` refusal line in the body. git does not print the body of a refused `POST`, but prints that of a refused advertisement: the limit is therefore also checked, without counting, on `GET info/refs?service=git-receive-pack`, the first request of every push, so the user sees the same line as before (security test T-PUSH-08).
2. Push permit (`try_acquire`), for a push request only: `503` with `Retry-After: 15` (plan decision 6: about the time of a one-commit push once the upstream answers normally; to be revisited with the push queue, lot R3 of the study in pull request #90). The permit is passed to `receive` and held until the response is built, as before. Git's pre-flight request (declared `Content-Length: 4`) takes no permit: it only checks access. `receive` reads its body in memory (at most 4 bytes, within the 30 s idle limit) before creating any working directory or starting any git process, answers it as before (200, same headers, empty body) when it is exactly `0000`, and refuses anything else (400): a member sending pre-flight requests in a loop costs neither a directory nor a process (unit test `preflight_creates_no_work_directory`). It takes a read lease on josh-proxy, not a write lease: it writes nothing, and the lease is still needed because the name lookup (`person`) may read the rules through josh-proxy when they are not in memory. A real push cannot pass for it: hyper enforces the declared length, and with `Transfer-Encoding: chunked` it drops `Content-Length` before the handler sees it (unit test `chunked_body_never_keeps_a_declared_length`: the handler sees no declared length and reads the whole body), so such a request is counted and needs a permit. Security test T-PUSH-09: while another identity holds stalled pre-flight requests, a member's push succeeds with a single permit. Load scenario D1 now probes the refusal with a real push request (a ref update command then flush): its former probe, a bare `0000` body, is exactly a pre-flight request and is no longer refused.
3. In `receive`, the write-permission check that caps the body read for an identity without write access uses the rules at the tip last read (`known_head`, in memory: `person` resolved the name from them a moment earlier). It only sizes the body read; the push is checked against a tip read afterwards (`run_push` step 2), unchanged. A fresh read is done only if no tip is known.

- Rejected: keep the rate limit after the body read, with its Git-formatted refusal line. An identity at its limit would still take a permit and hold it during the body read, which is what lets one identity crowd out the others. The refusal stays readable thanks to the check on the advertisement.
- Rejected: wait for a permit (queue) instead of refusing. Needs keepalive during the wait (lot 6, defect H) and bounds every request by the host's 15 min limit; plan decision 6 keeps the refusal.
- Rejected: per-identity concurrency cap (one permit per identity). With `GITACL_MAX_CONCURRENT_PUSHES=1` (recommended configuration) it changes nothing, and it would refuse an agent's legitimate retry while its previous attempt is still being read.

Order of the checks of a push, after this change: (1) URI length, (2) path and route, (3) identity (401), (4) workspace (404), (5) directory from memory if the rules are cached (403), (6) rate limit (429, checked on the advertisement and the pre-flight request, counted on the push request), (7) push permit for a push request (503), (8) josh lease and hardening, (9) name in `.org/users.yaml` at the tip (403, loads the rules if needed), (10) declared size, write permission from memory sizing the body read, body read, (11) commands, then `run_push` with the full check at a fresh tip.

Security. No check moves after a write or disappears: the push is still checked in full at a tip read during the push. An identity without write access is now limited before it takes a permit (rate limit), and its body read is capped at 4 MiB as before. Residual, unchanged by this change: such an identity can hold a permit while sending its (≤ 4 MiB) body slowly, within the existing slow-body limits (30 s idle, 1 KiB/s average); the rate limit bounds how many times per minute.

### 3. `/ready` answered from memory

The network checks (identity provider, tenant resolver, josh lease and hardening, tip, rules at the tip) move to a background refresh (`readiness.rs`), at most one at a time, started by a probe when the last refresh is older than 5 s, failed, or describes another tip than the one requests see. The refresh runs in its own task, for at most 30 s (`READY_REFRESH_TIMEOUT`): past it, it is cancelled and recorded as failed; a panic abandons it. Neither can leave it marked running.

`/ready` and `/healthz` are outside the in-flight request limit (`GITACL_MAX_CONNECTIONS`), as the study in pull request #90 requires: `/ready` no longer makes network calls in the probe, and the host's probe is answered while requests fill the limit (unit test `ready_is_outside_the_connection_limit`). Since it is public and outside that limit, it has its own bounds: at most 16 probes in progress (`READY_MAX_PROBES`; beyond, the probe answers from memory without waiting, unit test `ready_probes_are_bounded`), and the pack count of josh-proxy's internal repo, read from its directory on each probe, is reused for 1 s (`PACK_COUNT_TTL`, unit test `pack_count_is_reused_for_one_second`).

When all 16 probe slots are occupied, an additional probe answers immediately from the in-memory state. A recent successful state returns 200, so a healthy instance stays ready during a probe flood. A cold, stale, failed, or invalid state has no successful state to reuse and returns 503 immediately. This fail-closed fallback preserves the readiness contract while keeping the public endpoint bounded.

The meaning is unchanged (200 only if the instance can serve): a probe answers 200 only if josh-proxy is hardened and usable (checked locally on every probe, as before), the last refresh succeeded, a successful tip read happened less than 60 s ago (by the refresh or by any request, `last_head` now records when), and the rules at the tip requests last saw are not known to be invalid (`AclStore::cached_rules`, memory only). A failure is never trusted: it always triggers a refresh, so recovery is seen on the next probe.

Waiting: a probe that cannot answer at once waits for the refresh at most 0.4 s when a recent success is known (so the answer stays under the 1 s budget whatever josh-proxy is doing), 5 s otherwise (cold start, outage, invalid rules at the tip). This keeps the existing one-shot checks of the e2e suites true (`/ready` 503 right after an invalid permission commit, 200 right after its fix) without a network call in the probe itself.

Without a fixed repository (SaaS image), no request-side tip read can confirm the service, and the control plane is the dependency to watch (multi-tenant scenario M12: control plane stopped, `/ready` 503 at once). There, as before, a success is never reused: every probe waits for a refresh, at most 5 s, shared by concurrent probes.

Reuse delay: 60 s here, against 10 s (`GITACL_READY_CHECK_SECS`) in the study of pull request #90; the value is kept for this change and will be replaced by that setting in lot R1.

`/ready` and `/healthz` return empty bodies for both success and failure. Fixed reason classes remain in the logs for operators and are never exposed through the public probe body.

- Rejected: periodic background polling. It would add upstream operations when nobody probes (the load suite counts them per command: A1, L1) and cost GitHub calls on idle instances.
- Rejected: strict "answer the last result, never wait". At cold start and after an outage, `/ready` would lag one probe behind reality; Railway probes repeatedly so it would converge, but the e2e suites' one-shot checks (scenarios 02 and 03) would become flaky.
- Rejected: keep the lock and add a timeout to the inline probe. The lock still serializes probes, and a timeout gives 503 under saturation, which tells the host the instance is down when it is only busy.

## Overlaps

- Pull request #88 (OpenTelemetry) touches `lib.rs`, `proxy.rs`, `push.rs`: textual conflicts likely in `serve` and `receive`, no semantic overlap.
- Pull request #74 (service accounts) touches `proxy.rs` (`person`): the admission key uses the authenticated subject, unaffected by how names are resolved.
- Issue #68 (OSS image on `JoshPool`): if done, the gateway manages josh-proxy's lifecycle; `josh.shutdown()` already runs after the bounded drain, so the order holds without the entrypoint.
- Lot 2 (#83, push read-back in `run_push`): no shared lines; this change does not touch `run_push`.

## Risks

- A host whose kill delay is shorter than `GITACL_DRAIN_SECS` still cuts requests: documented in `server/README.md` and `dist/railway/README.md`; the Railway template sets 40 s.
- `/ready` can answer 200 for up to 60 s after the upstream starts hanging (refresh not finished, last success recent), with a fixed repository. Before, the probe itself hung for the same reason.
- A push still in progress beyond `GITACL_DRAIN_SECS` can be written on GitHub while the client sees a failure (defect F, issue #83, handled by pull request #89 for the rest).
- Telemetry (pull request #88): the network checks of `/ready` run in a background task, outside the request being traced, so their steps are no longer measured; `/ready` is only counted. Refusals at push admission (directory 403, rate limit 429, permit 503) have no phase of their own: only the HTTP status of the request is recorded.
