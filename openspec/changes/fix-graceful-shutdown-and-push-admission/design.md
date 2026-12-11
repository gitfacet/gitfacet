# Design

## Context

Measured with the load suite (`tests/e2e/run-load.sh`, quick profile, upstream latency 150 ms per request), on the head of pull request #87 then with this change:

| Scenario | Before | After |
|---|---|---|
| G1: read in flight at SIGTERM | fails after 2.1 s (josh-proxy killed) | succeeds in 12.2 s, new request refused (connection refused), exit 0 |
| D1: extra push refused | p50 7.7 s, max 10.7 s | p50 0.00 s, max 0.00 s, 503 + `Retry-After` |
| D1: `/ready` during saturation | up to 10.7 s | at most 0.41 s, always 200 |
| D1: reads during saturation | up to 15.3 s | up to ~4 s (budget 3 s: read-path lots) |

## Technical choices

### 1. Shutdown: drain the gateway, then stop josh-proxy

`dist/entrypoint.sh` sends INT to the gateway only, waits for it to exit (a trap interrupting `wait` is handled by a loop), then sends TERM to josh-proxy and exits 0. The gateway (`lib.rs`) uses axum's graceful shutdown (listener closed at once: new connections refused) wrapped in `drain_bounded`: once the signal is received, it waits at most `GITACL_DRAIN_SECS` for the in-flight requests, then drops them and returns `Ok` (exit 0), so a stuck request cannot delay the stop beyond the host's kill. `josh.shutdown()` (no-op for the static josh, stops the pool in the SaaS image) still runs after the drain, in the same order.

- Default 30 s: a one-commit push or a large clone fits; the host's delay must be larger (Railway `drainingSeconds = 40` in the template, Docker `stop_grace_period: 40s`). Railway's default is to kill without delay, so without the setting the fix has no effect there.
- Rejected: stop josh-proxy at the same time and let it finish its own requests. josh-proxy r26.08.28 has no drain delay option; it exits on TERM.
- Rejected: a fixed delay in the script (`sleep 30`) before TERM to josh. It slows every stop even when nothing is in flight, and is not tied to the gateway's actual drain.
- Rejected: keep serving new requests during the drain (`/ready` 503 only). The host switches traffic on deploy anyway; refusing at once gives clients a clear error to retry instead of a request cut at the kill.

### 2. Push admission before any read

`App::admit_push` runs in `handle` right after identity and tenant resolution, before the josh lease, the identity's name lookup in `.org/users.yaml` (`person`), the tip and the body. Load scenario D1 showed why it must be that early: once the holder's write reaches the upstream, the tip moves, and the next requests wait for the rules at the new tip to load (`person` → `rules_at`); a check placed inside `receive` still took 1.4 s.

1. Rate limit, keyed by workspace + issuer + subject (the authenticated identity, known before the name lookup; a name maps to exactly one subject, so the key is per person as before). Only the push request is counted: Git's `0000` pre-flight request (declared length 4, followed by the push itself) is checked but not counted, so a large push costs one slot as before. Over the limit: `429 Too Many Requests` with `Retry-After` = seconds until the oldest attempt leaves the one-minute window, and the `rate-limit` refusal line in the body. git does not print the body of a refused `POST`, but prints that of a refused advertisement: the limit is therefore also checked, without counting, on `GET info/refs?service=git-receive-pack`, the first request of every push, so the user sees the same line as before (security test T-PUSH-08).
2. Push permit (`try_acquire`): `503` with `Retry-After: 15` (plan decision 6: about the time of a one-commit push once the upstream answers normally). The permit is passed to `receive` and held until the response is built, as before.
3. In `receive`, the write-permission check that caps the body read for an identity without write access uses the rules at the tip last read (`known_head`, in memory: `person` resolved the name from them a moment earlier). It only sizes the body read; the push is checked against a tip read afterwards (`run_push` step 2), unchanged. A fresh read is done only if no tip is known.

- Rejected: keep the rate limit after the body read, with its Git-formatted refusal line. An identity at its limit would still take a permit and hold it during the body read, which is what lets one identity crowd out the others. The refusal stays readable thanks to the check on the advertisement.
- Rejected: wait for a permit (queue) instead of refusing. Needs keepalive during the wait (lot 6, defect H) and bounds every request by the host's 15 min limit; plan decision 6 keeps the refusal.
- Rejected: per-identity concurrency cap (one permit per identity). With `GITACL_MAX_CONCURRENT_PUSHES=1` (recommended configuration) it changes nothing, and it would refuse an agent's legitimate retry while its previous attempt is still being read.

Security. No check moves after a write or disappears: the push is still checked in full at a tip read during the push. An identity without write access is now limited before it takes a permit (rate limit), and its body read is capped at 4 MiB as before. Residual, unchanged by this change: such an identity can hold a permit while sending its (≤ 4 MiB) body slowly, within the existing slow-body limits (30 s idle, 1 KiB/s average); the rate limit bounds how many times per minute.

### 3. `/ready` answered from memory

The network checks (identity provider, tenant resolver, josh lease and hardening, tip, rules at the tip) move to a background refresh (`readiness.rs`), at most one at a time, started by a probe when the last refresh is older than 5 s, failed, or describes another tip than the one requests see. A panic in the refresh is caught (inner task) so it cannot leave the refresh marked running.

The meaning is unchanged (200 only if the instance can serve): a probe answers 200 only if josh-proxy is hardened and usable (checked locally on every probe, as before), the last refresh succeeded, a successful tip read happened less than 60 s ago (by the refresh or by any request, `last_head` now records when), and the rules at the tip requests last saw are not known to be invalid (`AclStore::cached_rules`, memory only). A failure is never trusted: it always triggers a refresh, so recovery is seen on the next probe.

Waiting: a probe that cannot answer at once waits for the refresh at most 0.4 s when a recent success is known (so the answer stays under the 1 s budget whatever josh-proxy is doing), 5 s otherwise (cold start, outage, invalid rules at the tip). This keeps the existing one-shot checks of the e2e suites true (`/ready` 503 right after an invalid permission commit, 200 right after its fix) without a network call in the probe itself.

Without a fixed repository (SaaS image), no request-side tip read can confirm the service, and the control plane is the dependency to watch (multi-tenant scenario M12: control plane stopped, `/ready` 503 at once). There, as before, a success is never reused: every probe waits for a refresh, at most 5 s, shared by concurrent probes.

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
- `/ready` can answer 200 for up to 60 s after the upstream starts hanging (refresh not finished, last success recent). Before, the probe itself hung for the same reason.
