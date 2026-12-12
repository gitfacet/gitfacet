# Proposal

## Why

A push written upstream can be announced refused (defect F, issue #83). On December 11, 2026, during a restart, commit `a893b47b` was written on GitHub, then the gateway told the client `denied: refs/heads/main: upstream` and logged `ALERT: write accepted by josh but pushed commit does not match the view at the new tip`. An agent that believes its push failed retries, wastes time, and loses trust in the gateway.

In `run_push` (`server/crates/gateway/src/push.rs`, step 10), three paths lead to a false refusal:

1. the read-back of the upstream tip fails after the write (josh stopping, upstream slow): `Refused(upstream)`;
2. the write succeeded but the read-back is stale (`after == head`), or computing the view at the new tip fails (`.ok()` swallows the error): ALERT then `Refused(upstream)`;
3. the write call failed (answer lost, timeout) although the upstream applied it: `classify_upstream_failure` is called without checking whether the tip is the replayed commit.

The load suite reproduces paths 3 and 1 (scenarios F1 and F2 of `add-load-robustness-requirements`).

## What Changes

- After **every** write attempt (succeeded, failed, or interrupted), the gateway reads the upstream tip back, uncached, with retries, 10 s in all (ancestry check included), and the upstream state decides:
  - tip == replayed commit, or tip descending from it (another push landed right after): **accepted**;
  - write failed and the tip provably cannot contain the commit (the upstream's own status line refusing `main`, relayed by josh, and the tip read twice on the base, or the tip moved past the base along a fully known history without it): **refused** (`amont`, classified explanation, as today);
  - anything else (failed write without an upstream answer and tip still on the base, tip unreadable, older than the base or not related within 100 commits and 10 s, commit missing after a write reported ok — an anomaly logged as an alert): failed status with the fixed line `git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never a refusal.
- The check "the identity's view of the written commit is the client's commit" no longer decides the outcome: a mismatch is logged as an alert and the client gets a fixed warning line with its accepted push.
- `controle-push`: requirement "Push result read back from the upstream repository" rewritten, requirement "View of the written commit does not decide the push" added.

Out of scope: the shutdown order of josh and the gateway (lot 1, issue #84), the cost of the read-back itself (lot 3, head service), and concurrent pushes on the same base (lot 7, issue #82).

## Capabilities

### Modified Capabilities

- `controle-push`: "Push result read back from the upstream repository" and "Upstream repository refusal" (modified: a refusal `amont` requires the upstream's status line refusing `main`), "View of the written commit does not decide the push", "Upstream refusal text not relayed" (sentences moved from "Upstream repository refusal", unchanged) and "Failed write without an upstream status line" (added).

## Impact

- Code: `server/crates/gateway/src/push.rs` only (end of `run_push`, `Verdict`, `Outcome`); no permission check moves: everything happens after the decision to write.
- Tests: unit table of outcomes in `push.rs`; F1 and F2 removed from `tests/e2e/load/known-failures.tsv` (F1 now accepted; F2 answers "push outcome unknown" until lot 1 changes the shutdown order).
- Behavior: a write failure without an upstream answer and a tip still on the base now answers "push outcome unknown" after up to 10 s instead of a refusal; refusals with the upstream's status line (conflict, rule) are unchanged; a service token refused by the upstream (no status line) now answers "unknown" with an alert and token eviction. The ancestry fetch is bounded in time (10 s), commits (100) and size (50 MiB).
