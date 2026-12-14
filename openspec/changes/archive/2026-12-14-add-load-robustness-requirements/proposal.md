# Proposal

## Why

The stress test of December 11, 2026 (one all-in-one instance on Railway in front of a 1.3 GiB GitHub repository, 150 folders, up to 100 simulated clients) showed that the gateway keeps its promises on permissions but not on speed or robustness:

- every no-op `git` command costs ~2 s, and the instance serves ~31 commands per minute whatever the number of clients (p95 of 183 s with 100 clients);
- a one-commit push takes 80-130 s and 3-4 GB of memory, whatever its size;
- at 5 pushes per minute the instance collapses (1 push accepted out of 50, `/ready` silent for 6.5 min);
- two pushes on separate folders conflict; a push written upstream can be announced refused; a restart breaks requests in flight; a long push is cut by the host after 5 min of silence; reads under load are refused with "access rules unavailable".

None of the current specifications sets a budget for time, throughput or memory, or says what happens under saturation, on shutdown or during a long push. The load suite (`tests/e2e/run-load.sh`) now reproduces each defect locally; it needs requirements to test against.

## What Changes

- New capability **`load-robustness`**: budgets and behavior under load, restart and long operations (scenarios A1-N1 of the load suite).
- **`controle-push`** modified: concurrent pushes on separate folders (scenario E1) and a push outcome that is never "refused" when the commit was written (scenarios F1, F2).

Out of scope: the product fixes themselves (one issue per defect, #78 to #86), and any test against the real GitHub or Railway. The technical choices of the suite (instrumented relay, counters, strict expected failures, synthetic profiles, CI split) are recorded in `design.md`.

Every requirement below is marked:

- **[EXISTING]**: already promised by a canonical specification, restated with a measurable scenario;
- **[NEW]**: not promised today. **Product decision for the maintainer** before it becomes canonical: the budgets and behaviors are proposals derived from the stress test.

## Capabilities

### New Capabilities

- `load-robustness`: cost of reads and pushes, behavior under saturation, shutdown, long pushes, history length, restart and cold start.

### Modified Capabilities

- `controle-push`: "Write on the checked head" (concurrent pushes on separate folders), "Push result read back from the upstream repository" (outcome when the read-back is impossible).

## Impact

- Tests: `tests/e2e/run-load.sh`, `tests/e2e/load/` (already added; scenarios A1-I1 are listed as expected failures until the code meets these requirements).
- Code to change later (not in this change): `server/crates/gateway/src/proxy.rs` (head read per command, `/ready`), `push.rs` (cost of a push, permit order, read-back, keepalive), `server/crates/core/src/acl_store.rs` (rules loading), `dist/entrypoint.sh` (shutdown order, josh upstream caching).
- No change to the permission model, the views or the refusal format.
