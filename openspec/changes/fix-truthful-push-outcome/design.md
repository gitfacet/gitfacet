# Design

## Context

Step 10 of `run_push` decided the client's outcome from three signals: the exit status of `git push` to josh, one read of the upstream tip, and the identity's view recomputed at that tip. Each signal can be missing or wrong while the upstream already holds the commit: josh loses the upstream answer, josh stops during a restart, the view cannot be computed. The load suite reproduces two of these paths: F1 (answer dropped after the upstream applied the write) and F2 (SIGTERM while the upstream holds its answer).

GitHub, not the gateway, is the reference: the outcome must follow its state. Requirement already on `main`: a client told that its push was refused MUST find its commit absent upstream.

Notation: H = tip before the push (base of the checks), C = commit written by the gateway (replayed onto H, parent H), G = tip read back after the write.

## Technical choices

### 1. Decision table (`decide_outcome`, unit-tested)

"Answered" = the write failed and `classify_upstream_failure` recognized an explicit upstream refusal (conflict, permissions, rule): the upstream did answer, the answer was not lost.

| Write call | G read back | Outcome |
|---|---|---|
| ok or failed | C | accepted |
| ok or failed | descendant of C (another push landed right after) | accepted |
| failed, answered | H | refused, classified cause (#23) |
| failed, not answered (timeout, connection cut, josh gone) | H for the whole budget | unknown |
| ok | H for the whole budget (stale read) | unknown + alert |
| failed | descendant of H, complete history above H without C | refused, `MAIN_MOVED` |
| ok | descendant of H without C | unknown + alert (anomaly) |
| any | unreadable, older than H, beyond the bounds, unrelated | unknown |

"Unknown" is a failed status (`ng main push outcome unknown`) with the fixed line `git-acl: push outcome unknown: run git fetch to check whether your commit is on main`. It is never worded as a refusal.

A refusal therefore needs a proof that C cannot be upstream: either the upstream said no (answered) and the tip is still H, or the tip moved past H along a history that is fully known and lacks C (main only accepts fast-forwards, so C, child of H, can no longer land).

### 2. Read-back loop (`read_back_loop`, unit-tested with a scripted store)

- One deadline, 10 s after the write attempt (`READ_BACK_BUDGET`). Each read of G and each ancestry check is bounded by the time left to that deadline; there is no floor, so the whole read-back never exceeds 10 s (plus the time to kill a git process on expiry). A relation that would need more time answers "unknown".
- Reads go through `PolicyStore::head` (josh GraphQL, no gateway cache; josh re-fetches the upstream on every call with its default `cache_duration = 0`).
- It stops on the first observation that settles (`settles`): G is C or below it; G is past H without C; G is H and the write failed with an explicit answer. Otherwise it retries with a backoff of 0.25 s doubling up to 2 s.
- A failed or late read, or a failed ancestry check, resets the observation to "unknown". An older observation (for example H read once before josh stopped) is kept only for the logs: it cannot turn into a refusal.
- Cost: zero extra reads for an accepted push or an explicit refusal; up to 10 s for an unexplained failure, a rare case where waiting is the point.

### 3. Ancestry check, bounded in time and volume (`Work::relate`, tested against `git http-backend`)

When G is neither C nor H, the replay repository (the second, unfiltered one of step 9; never the identity's repository, SEC-03) points a ref at C and fetches G from josh pinned on it (`+refs/heads/_<G>`) with `--depth=100`, C and H offered as known commits. Then, proofs only:

- C reachable from G → descendant (accepted);
- H reachable from G, and none of the commits between them (`rev-list G ^H`) is a shallow boundary, and C not reachable → moved;
- anything else (G older than H, H beyond 100 commits, unrelated history, fetch error or expiry) → unknown.

Volume: at most 100 commits, and only the objects missing next to C and H; the time bound (what is left of the 10 s) kills the fetch otherwise. A G whose history is unrelated to H can still transfer up to one full tree within that time; the temporary repository is deleted at the end of the push.

### 4. A failed or interrupted write call is a write attempt

An error of `Work::output` (timeout, spawn failure) used to end the push with a 502 although the upstream may have applied the write. It now counts as a failed write without an upstream answer and goes through the same read-back.

### 5. The view check becomes an alert and a warning — **to be validated by Antoine** (plan §6, decision 4)

After an accepted push, the gateway recomputes the identity's view of the written commit C (the view josh computes at C, not at a later tip). If it is not the client's commit (for example a push that changes the author's own rights), it logs `ALERT: push written but the identity's view of the written commit is not the pushed commit` and sends the fixed line `git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run git pull --rebase before your next push`. If the view cannot be computed, only a warning log. The alternative left to Antoine: answer "unknown" in that case instead of success with a warning.

### 6. Messages, logs and security

- Every line sent to the client is a constant (`OUTCOME_UNKNOWN`, `UNKNOWN_REASON`, `VIEW_DIFFERS`); no upstream or josh text reaches the client (SEC-25, T-FUITE-04).
- Logs at warn level carry no free-form upstream text: failures of the read-back and of the ancestry check log a fixed phrase; the detail goes to debug level after `mask_credentials`.
- Nothing changes before the write: the permission checks (steps 2 to 8), the replay onto H and the write itself are untouched. The read-back only reads the branch tip and commits of the unfiltered history, with the service credentials already used for the write, in the replay repository.
- An "accepted" answer requires the upstream tip to contain the gateway's own C, which can only exist after all checks passed.
- Refusal code: the specification names it `amont`; the code currently prints `upstream` (`Code::Upstream`), as for every other `amont` refusal of `controle-push`. This change does not touch that label.

## Alternatives considered

- **Keep the view check as the acceptance criterion** (the previous rule): rejected. The view is derived data computed through josh, which may be stopping or slow exactly when the write's answer was lost; it turned written pushes into refusals (incident of December 11). The upstream tip is the primary fact; the view only matters for the client's next fetch, hence a warning.
- **Refuse when the write failed and the tip is still H** (whatever the failure): rejected; without an upstream answer, josh may still be pushing, and a client told "refused" could find its commit upstream.
- **Trust the exit status of the write call when the read-back fails** (accept when josh said ok): rejected for now, to follow the requirement added by `add-load-robustness-requirements` ("cannot be read back → outcome unknown"). The status of josh is exactly the signal that proved unreliable. To be reconsidered by Antoine if "unknown" proves too frequent after lot 3.
- **Accept only a tip exactly equal to C**: rejected; two pushes can run at the same time, and a push written right after C would turn C's outcome into "unknown" although it is written.
- **Ancestry by an unbounded fetch of G**: rejected; a G outside H's history could make josh send the whole history. Depth 100 plus the time bound, and "unknown" when the bounded history does not prove anything.
- **Treat any G other than H and C as "main moved"**: rejected; a stale read older than H would become a refusal.
- **Read the upstream directly (`git ls-remote` with the service token) instead of through josh**: deferred to lot 3 (head service, plan §6 decision 9). Through josh, a read-back during a shutdown fails while josh is gone, which yields "unknown" rather than "accepted" in F2; still never a false refusal.
- **Longer budget (30-60 s), or a floor for the ancestry check beyond the budget**: rejected; the client stays blocked, and a host cuts silent pushes after 5 min (#85). 10 s in all covers a josh restart race without holding the client long.

## Risks

- During a shutdown, F2 depends on the shutdown order (lot 1, #84): josh stopped at the same time as the gateway makes the read-back fail, and the client gets "unknown" (truthful). With lot 1, josh outlives in-flight pushes and the answer becomes "accepted".
- An unexplained write failure now answers "unknown" after up to 10 s instead of a refusal; the client is told to `git fetch` before retrying.
- A tip read back more than 100 commits past H, or reached only through merges beyond the bound, answers "unknown".
