# Proposal

## Why

Defect #85 (H), found by the stress test of December 11, 2026 (lot 6 of the correction plan): while the gateway processes a push (rights check, rebuild of the commits on the full tree, upstream write, read-back of `main`), the client receives nothing at all. A host or proxy that closes idle connections (Railway: 5 min; some corporate proxies: 30 to 60 s) cuts a slow push, and the user sees a network error while the write may have happened. Load scenario H1 (upstream holding its answer to the write for 25 s) measures the longest silence seen by the client: 25 s, against 10 s at most in `load-robustness` "Push keepalive" ([NEW] in `add-load-robustness-requirements`).

## What Changes

- Like Git's own `receive.keepAlive` (`builtin/receive-pack.c`, default 5 s): once the push body is fully received and the client negotiated `side-band-64k`, a push whose processing lasts longer than `GITACL_PUSH_KEEPALIVE_SECS` (new, default 5, 0 to 8, 0 disables) starts its HTTP 200 response and sends Git's empty side-band packet `0005\x01` at once, then at each interval, then the final status. A push that ends within the interval, or without side-band, or with the setting at 0, keeps its exact response (same status codes and bodies as today).
- An error found after the response started (rules or view unreadable, upstream unavailable, local git failure, processing task failure) is sent in the Git status as a failed update (`unpack ok`, `ng refs/heads/main <fixed git-acl: line>`), or on side-band channel 3 without `report-status`: `git push` fails with the same fixed message. The outcomes of `fix-truthful-push-outcome` (accepted, refused, unknown) are sent unchanged after the keepalives.
- The processing runs in its own task holding the push permit until the result. Dropping the response (client gone, shutdown deadline) aborts it before the upstream write starts, as a dropped handler was cancelled before; once the write has started, it runs to its outcome and logs it (fixed text, workspace). The shutdown drain also waits for push permits, within the same deadline.
- Telemetry: `push.receive` lasts until the final status is sent; a request whose error is reported in the Git status keeps the outcome of that error (`error` or `refused`) with status class `2xx`.

## Capabilities

### Modified Capabilities

- `controle-push`: new "Push keepalive interval", "Whole response without keepalive", "HTTP code of an error decided after the push body", "Errors after the push response has started", "Push outcome after keepalives", "Keepalive does not extend a push", "Client gone during a streamed push".

Several requirements impose an HTTP code for errors that can now be found after a push response started (`vue-filtree`, `format-permissions`, `image-deployable`, `resolution-droits`, `banc-e2e`; list in `design.md`). They are not modified: the general requirement "HTTP code of an error decided after the push body" states that, once the response has started, they are met by a failed update in the Git status with the same fixed explanation, and that the HTTP code still applies before.

The client-visible guarantee stays `load-robustness` "Push keepalive" of `add-load-robustness-requirements` (data at least every 10 s); "Push keepalive interval" adds the default (5 s) and the setting, under a different name. Task 3.8 of that change is checked.

Requirements already modified by `fix-graceful-shutdown-and-push-admission` (#92) and `fix-truthful-push-outcome` (#89) are not touched.

Related: `openspec/changes/archive/2026-12-14-add-load-robustness-requirements/` ([NEW] "Push keepalive" of `load-robustness`, scenario H1). This change meets it with a 5 s interval (H1 removed from `tests/e2e/load/known-failures.tsv`).

## Impact

- Code: `server/crates/gateway/src/{config.rs,push.rs,proxy.rs,telemetry.rs}`.
- Configuration: new `GITACL_PUSH_KEEPALIVE_SECS` (`server/README.md`, `dist/railway/README.md`).
- Client-visible: a push longer than 5 s now gets data every 5 s; an error found after that point is printed by git as `! [remote rejected] HEAD -> main (git-acl: …)` instead of `RPC failed; HTTP 5xx`. Exit code 1 in both cases.
- Security: no check moved or removed; the keepalive packet carries no data; only fixed `git-acl: ` lines reach the client (see `design.md`).
