# Design

## Context

Step 10 of `run_push` decided the client's outcome from three signals: the exit status of `git push` to josh, one read of the upstream tip, and the identity's view recomputed at that tip. Each signal can be missing or wrong while the upstream already holds the commit: josh loses the upstream answer, josh stops during a restart, the view cannot be computed. The load suite (PR #87) reproduces two of these paths: F1 (answer dropped after the upstream applied the write) and F2 (SIGTERM while the upstream holds its answer).

GitHub, not the gateway, is the reference: the outcome must follow its state.

## Technical choices

### 1. The upstream tip is the only proof

Decision table (`decide_outcome`, unit-tested):

| Write call | Tip read back | Outcome |
|---|---|---|
| ok or failed | replayed commit | accepted |
| ok or failed | unreadable within 10 s | unknown |
| ok | base H or another commit | unknown |
| failed | base H | refused, classified cause (#23) |
| failed | another commit | refused, `MAIN_MOVED` |

"Unknown" is a failed status (`ng main push outcome unknown`) with the fixed line `git-acl: push outcome unknown: run git fetch to check whether your commit is on main` (wording of the requirement added by `add-load-robustness-requirements`). It is never worded as a refusal.

The replayed commit is compared by SHA: the gateway built it (`replay_on`), so the upstream tip equal to it proves the write, with nothing to recompute.

### 2. Bounded retries until the read is conclusive

`read_back` reads the tip through `PolicyStore::head` (josh GraphQL, no gateway cache; josh re-fetches the upstream on every call with its default `cache_duration = 0`). It stops on the first conclusive read (`conclusive`):

- the tip is the replayed commit;
- the write failed and the tip moved to another commit (a fast-forward on H can no longer land);
- the write failed and the upstream explicitly answered it (`classify_upstream_failure` recognized a conflict, permission or rule message): the answer was not lost.

Otherwise (read error, write ok with another tip, failed write without answer and tip still on H) it retries with a backoff of 0.25 s doubling up to 2 s, for 10 s in total, each attempt bounded by the time left. Cost: zero extra reads for an accepted push or an explicit refusal; up to 10 s for an unexplained failure, a rare case where waiting is the point.

### 3. A failed or interrupted write call is a write attempt

An error of `Work::output` (timeout, spawn failure) used to end the push with a 502 although the upstream may have applied the write. It now counts as a failed write with no upstream answer and goes through the same read-back.

### 4. The view check becomes an alert and a warning — **to be validated by Antoine** (plan §6, decision 4)

After an accepted push, the gateway still recomputes the identity's view at the new tip. If it is not the client's commit (for example a push that changes the author's own rights), it logs `ALERT: push written but the pushed commit does not match the view at the new tip` and sends the fixed line `git-acl: warning: push accepted, but your view of main at the new head is not your commit (for example after a permissions change): run git pull --rebase before your next push`. If the view cannot be computed, only a warning log. The alternative left to Antoine: answer "unknown" in that case instead of success with a warning.

### 5. Messages and security

- Every line sent to the client is a constant (`OUTCOME_UNKNOWN`, `UNKNOWN_REASON`, `VIEW_DIFFERS`); no upstream or josh text reaches the client (SEC-25, T-FUITE-04), and the stderr of `git push` stays in debug logs, masked.
- Nothing changes before the write: the permission checks (steps 2 to 8), the replay onto H and the write itself are untouched. The read-back only reads the branch tip with the service credentials already used for the write.
- An "accepted" answer now requires the upstream tip to be the gateway's own replayed commit, which can only exist after all checks passed.

## Alternatives considered

- **Keep the view check as the acceptance criterion** (the previous rule): rejected. The view is derived data computed through josh, which may be stopping or slow exactly when the write's answer was lost; it turned written pushes into refusals (incident of December 11). The upstream tip is the primary fact; the view only matters for the client's next fetch, hence a warning.
- **Trust the exit status of the write call when the read-back fails** (accept when josh said ok): rejected for now, to follow the requirement added by `add-load-robustness-requirements` ("cannot be read back → outcome unknown"). The status of josh is exactly the signal that proved unreliable. To be reconsidered by Antoine if "unknown" proves too frequent after lot 3.
- **Read the upstream directly (`git ls-remote` with the service token) instead of through josh**: deferred to lot 3 (head service, plan §6 decision 9). Through josh, a read-back during a shutdown fails while josh is gone, which yields "unknown" rather than "accepted" in F2; still never a false refusal.
- **Check that the replayed commit is an ancestor of a newer tip** (a later push landed on top before the read-back): rejected here; it needs the new tip's history in the replay repository (an unfiltered fetch). The case answers "unknown", which is truthful; concurrent pushes are lot 7 (#82).
- **Longer budget (30-60 s)**: rejected; the client stays blocked, and a host cuts silent pushes after 5 min (#85). 10 s covers a josh restart race without holding the client long.

## Risks

- During a shutdown, F2 still depends on the shutdown order (lot 1, #84): josh is stopped at the same time as the gateway, so the read-back fails and the client gets "unknown" (truthful). With lot 1, josh outlives in-flight pushes and the answer becomes "accepted".
- An unexplained write failure takes up to 10 s more before its refusal.
