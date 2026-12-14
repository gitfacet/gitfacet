# Proposal

## Why

Two defects found by the stress test of December 11, 2026 are fixed here (lot 1 of the correction plan):

- **#84 (G), restart breaks requests in flight.** `dist/entrypoint.sh` sent INT to the gateway and TERM to josh-proxy at the same time, so a read being drained by the gateway lost josh-proxy under it; the gateway's drain had no time limit either. Load scenario G1: the read in flight at SIGTERM fails.
- **#81 (D), collapse at 5 pushes per minute, admission part.** `receive` read the tip and the rules through josh-proxy *before* taking the push permit, so an extra push waited behind josh-proxy's queue (4-46 s on Dec 11) before getting its 503; and `/ready` read the tip through josh-proxy while holding a lock, so it stayed silent for 6.5 min. Load scenario D1: refusals 7.7 s at p50, `/ready` up to 10.7 s.

## What Changes

- **Shutdown**: on SIGTERM or SIGINT the gateway refuses new connections at once, lets requests in flight finish for at most `GITACL_DRAIN_SECS` (default 30 s, 1 to 30), then exits with code 0. In the all-in-one image, josh-proxy is stopped only after the gateway has exited. The 30-second upper bound leaves the fixed 40-second Railway and Compose grace periods enough time to stop josh-proxy after the drain.
- **Push admission**: right after the identity and the workspace are known, before josh-proxy, the tip read and the body: (0) directory check from the rules already in memory (same 403 as a read, nothing loaded); (1) per-identity rate limit (`GITACL_PUSHES_PER_MINUTE`), now answered `429` with `Retry-After` and also checked (not counted) on the push advertisement; (2) push permit, `503` with `Retry-After: 15` (was 5), never taken by Git's pre-flight request, which is read in memory (4 bytes) without a working directory or git process. The write-permission check that sizes the body read uses the rules at the tip already in memory.
- **`/ready`**: answered from memory, outside the in-flight request limit, background check bounded at 30 s, at most 16 probes at once. Network checks run in a single background refresh; a probe waits for it at most 0.4 s when a recent success is known (5 s otherwise), then answers from the last refresh, the last successful tip read by requests and the in-memory rules cache. When the probe bound is saturated, an extra probe answers immediately from that state: 200 for a recent successful state, 503 for a cold, stale, failed or invalid state. `/ready` and `/healthz` return empty bodies; reason classes are logged only.

## Capabilities

### Modified Capabilities

- `image-deployable`: new "Readiness answered from memory" (the meaning of "Readiness check endpoint" is unchanged), "Graceful shutdown", "Host stop delay".
- `controle-push`: new "Push admission before any read", "Push rate limit per identity", "Push permit refusal".

Related: `openspec/changes/archive/2026-12-14-add-load-robustness-requirements/` ([NEW] "Graceful shutdown" and "Push saturation" of `load-robustness`). This change meets "Graceful shutdown" (G1 removed from `known-failures.tsv`; F2, a push whose upstream answer arrives after SIGTERM, now finishes within the drain and is removed too, while F1 stays listed for #83) and the refusal and `/ready` parts of "Push saturation"; the read budget under push saturation (D1 reason `reads-slow-under-push-load`) depends on the read-path lots (3 and 4 of the plan: tip read by the gateway, josh-proxy as a SHA-addressed cache) and stays listed.

## Impact

- Code: `dist/entrypoint.sh`; `server/crates/gateway/src/{lib.rs,config.rs,limits.rs,proxy.rs,push.rs,readiness.rs}`; `server/crates/core/src/acl_store.rs` (`cached_rules`, read-only accessor).
- Configuration: new `GITACL_DRAIN_SECS`; `dist/railway/railway.toml` `drainingSeconds = 40`; `dist/docker-compose.yml` `stop_grace_period: 40s`.
- Client-visible: an extra push gets `Retry-After: 15` instead of 5; a push over the per-identity rate limit is refused at its first request (the advertisement) with HTTP `429`; git prints the same `rate-limit` refusal line as before.
- Security: no check removed or weakened; the rate limit now also bounds how often an identity can take a push permit, including an identity without write access (see `design.md`).
