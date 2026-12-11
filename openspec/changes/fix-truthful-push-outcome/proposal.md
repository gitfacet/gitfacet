# Proposal

## Why

A push written upstream can be announced refused (defect F, issue #83). On December 11, 2026, during a restart, commit `a893b47b` was written on GitHub, then the gateway told the client `denied: refs/heads/main: upstream` and logged `ALERT: write accepted by josh but pushed commit does not match the view at the new tip`. An agent that believes its push failed retries, wastes time, and loses trust in the gateway.

In `run_push` (`server/crates/gateway/src/push.rs`, step 10), three paths lead to a false refusal:

1. the read-back of the upstream tip fails after the write (josh stopping, upstream slow): `Refused(upstream)`;
2. the write succeeded but the read-back is stale (`after == head`), or computing the view at the new tip fails (`.ok()` swallows the error): ALERT then `Refused(upstream)`;
3. the write call failed (answer lost, timeout) although the upstream applied it: `classify_upstream_failure` is called without checking whether the tip is the replayed commit.

The load suite reproduces paths 3 and 1 (scenarios F1 and F2 of `add-load-robustness-requirements`).

## What Changes

- After **every** write attempt (succeeded, failed, or interrupted), the gateway reads the upstream tip back, uncached, with bounded retries (10 s in total), and the upstream state decides:
  - tip == replayed commit: **accepted**;
  - write failed and the tip shows the commit absent: **refused** (`upstream`, classified explanation, as today);
  - anything else (tip unreadable, or write reported ok but another tip): failed status with the fixed line `git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never a refusal.
- The check "the identity's view at the new tip is the client's commit" no longer decides the outcome: a mismatch is logged as an alert and the client gets a fixed warning line with its accepted push.
- `controle-push`: requirement "Push result read back from the upstream repository" rewritten, requirement "View at the new head does not decide the push" added.

Out of scope: the shutdown order of josh and the gateway (lot 1, issue #84), the cost of the read-back itself (lot 3, head service), and pushes landing on top of each other (lot 7, issue #82).

## Capabilities

### Modified Capabilities

- `controle-push`: "Push result read back from the upstream repository" (modified) and "View at the new head does not decide the push" (added).

## Impact

- Code: `server/crates/gateway/src/push.rs` only (end of `run_push`, `Verdict`, `Outcome`); no permission check moves: everything happens after the decision to write.
- Tests: unit table of outcomes in `push.rs`; F1 and F2 removed from `tests/e2e/load/known-failures.tsv` (F1 now accepted; F2 answers "push outcome unknown" until lot 1 changes the shutdown order).
- Behavior: a genuine refusal whose upstream answer was lost (no recognizable cause, tip still on the base) now takes up to 10 s more; refusals with an explicit upstream answer (conflict, permissions, rule) are unchanged.
