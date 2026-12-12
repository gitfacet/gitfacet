# Design

## Context

Step 10 of `run_push` decided the client's outcome from three signals: the exit status of `git push` to josh, one read of the upstream tip, and the identity's view recomputed at that tip. Each signal can be missing or wrong while the upstream already holds the commit: josh loses the upstream answer, josh stops during a restart, the view cannot be computed. The load suite reproduces two of these paths: F1 (answer dropped after the upstream applied the write) and F2 (SIGTERM while the upstream holds its answer).

GitHub, not the gateway, is the reference: the outcome must follow its state. Requirement already on `main`: a client told that its push was refused MUST find its commit absent upstream.

Notation: H = tip before the push (base of the checks), C = commit written by the gateway (replayed onto H, parent H), G = tip read back after the write.

## Technical choices

### 1. Decision table (`decide_outcome`, unit-tested)

"Upstream refusal" = the write failed and the output of the write call carries the upstream's own status line refusing `main` (`upstream_refusal`, details in §1b). A word found anywhere else in that output (`cannot lock ref`, `hook declined`…) never counts.

| Write call | G read back | Outcome |
|---|---|---|
| ok or failed | C | accepted |
| ok or failed | descendant of C (another push landed right after) | accepted |
| failed, upstream status line refusing `main` | H, read twice in a row 1 s apart | refused, cause classified from that line (#23) |
| failed, no upstream status line (timeout, connection cut, josh gone, answer lost) | H for the whole budget | unknown |
| ok | H for the whole budget (stale read) | unknown + alert |
| failed | descendant of H, complete history above H without C | refused, `MAIN_MOVED` |
| ok | descendant of H without C | unknown + alert (anomaly) |
| any | unreadable, older than H, beyond the bounds, unrelated | unknown |

"Unknown" is a failed status (`ng main push outcome unknown`) with the fixed line `git-acl: push outcome unknown: run git fetch to check whether your commit is on main`. It is never worded as a refusal.

A refusal therefore needs a proof that C cannot be upstream: either the upstream said no for `main` and the tip is still H on two reads, or the tip moved past H along a history that is fully known and lacks C (main only accepts fast-forwards, so C, child of H, can no longer land).

### 1b. What counts as an upstream refusal (`upstream_refusal`, tested on real josh output)

Josh does not push the client's pack itself: its `update` hook asks josh to run its own `git push` to the upstream, and relays that command's output on the sideband. Measured against josh-proxy r26.08.28 (load suite stack, git 2.50), every failure gives the same status line on our side, `[remote rejected] (hook declined)`, including the case where the upstream applied the write and its answer was lost (F1). Only the relayed output tells them apart:

| Case | Our `--porcelain` line for `refs/heads/main` | Upstream status line relayed by josh |
|---|---|---|
| upstream moved | `!` … `[remote rejected] (hook declined)` | `remote:  ! [rejected] JOSH_PUSH -> main (non-fast-forward)` |
| upstream hook refused | same | `remote:  ! [remote rejected] JOSH_PUSH -> main (pre-receive hook declined)` |
| answer lost after the write (F1) | same | none (`curl 52 Empty reply`, `hook declined to update`) |
| josh refuses our credentials | none | none |

The rule: our `--porcelain` status line for `refs/heads/main` (stdout, one tab-separated line per ref, chosen over parsing human-readable stderr) is a rejection, **and** a sideband line with a single `remote:` prefix reads `! [rejected] <src> -> main (<reason>)` or `! [remote rejected] …`. Lines the upstream sends itself arrive with two prefixes (`remote: remote:`) and never match. The cause shown to the client is classified from `<reason>` only. Before this rule, any marker in the whole error output counted, so F1's `hook declined` alone could turn a stale read of H into a refusal.

Consequence: a service token refused by the upstream (HTTP 401/403, no ref status) is no longer a refusal: "unknown" after 10 s. The token is still evicted (fresh token on the next call) and an alert logged, from the whole output, since that side effect is harmless if wrong. Decision 3.3 for Antoine.

### 2. Read-back loop (`read_back_loop`, unit-tested with a scripted store)

- One deadline, 10 s after the write attempt (`READ_BACK_BUDGET`). Each read of G and each ancestry check is bounded by the time left to that deadline; there is no floor, so the whole read-back never exceeds 10 s (plus the time to kill a git process on expiry). A relation that would need more time answers "unknown".
- Reads go through `PolicyStore::head` (josh GraphQL, no gateway cache; josh re-fetches the upstream on every call with its default `cache_duration = 0`).
- It stops on the first observation that settles (`settles`): G is C or below it; G is past H without C; G is H on two reads in a row (`REFUSAL_READS`, the second at least 1 s after the first, `REFUSAL_READ_GAP`) and the upstream refused `main`. A single read of H never settles: it may be stale. Otherwise it retries with a backoff of 0.25 s doubling up to 2 s.
- A failed or late read, or a failed ancestry check, resets the observation to "unknown". An older observation (for example H read once before josh stopped) is kept only for the logs: it cannot turn into a refusal.
- Cost: zero extra reads for an accepted push; one extra read and 1 s for an upstream refusal; up to 10 s for an unexplained failure, a rare case where waiting is the point.
- Logs: fixed phrases with the workspace (`tenant`); the detail of a failed read or check at debug level after `mask_credentials`.

### 3. Ancestry check, bounded in time, commit count and size (`Work::relate`, tested against `git http-backend`)

When G is neither C nor H, the replay repository (the second, unfiltered one of step 9; never the identity's repository, SEC-03) points a ref at C and fetches G from josh pinned on it (`+refs/heads/_<G>`), cut at H's committer date (`--shallow-since=<date of H>`), C and H offered as known commits. Then, proofs only:

- more than 100 commits between H and G → unknown;
- C reachable from G → descendant (accepted);
- H reachable from G, and none of the commits between them (`rev-list G ^H`) is a shallow boundary, and C not reachable → moved;
- anything else (G older than H, unrelated history, a merged branch forked below H, a fetch error or expiry) → unknown.

Volume, measured on the load suite stack (josh-proxy r26.08.28) with G = H + 1 over 160 commits whose files change at each commit: the former `--depth=100` received 490 objects and about 345 KB, because the replay repository only holds H, so the depth counted from G also brought about 99 commits below H with their trees and file versions. With the date cut: 3 objects and 704 bytes (G, its tree, one file). The unit test checks that relating H + 1 over 150 commits fetches G and H only.

- `--filter=tree:0` or `blob:none`: josh-proxy ignores them (`filtering not recognized by server`, tested); not used.
- `--depth` and `--shallow-since` cannot be combined (git's server refuses: `deepen and deepen-since (or deepen-not) cannot be used together`; through josh the connection is closed; both tested). The 100-commit bound is therefore checked after the fetch; the transfer is bounded by the date cut and by the time left to the 10 s.
- A wrong or non-monotonic date can only hide history (a commit older than H is cut, its child becomes a shallow boundary): the result is "unknown", never "accepted" (needs C actually reachable) nor "moved" (needs no shallow boundary above H). Tested with a commit dated before H above H, and above C. A G older than H selects nothing (git error): unknown.
Three bounds, each ending in "unknown":

- **Time**: the 10 s budget of the whole read-back; at the deadline the fetch is killed with its process group.
- **Commit count**: more than 100 commits between H and G (`ANCESTRY_MAX_COMMITS`), checked after the fetch.
- **Size**: 50 MiB written by the fetch at most (`ANCESTRY_MAX_BYTES`). The git process gets a file size limit (`setrlimit(RLIMIT_FSIZE)` set just before `exec`, inherited by `index-pack`) and `-c fetch.unpackLimit=1` keeps every received object in a single pack file, so the limit bounds the whole download. Beyond it the kernel stops the write (`SIGXFSZ`), `index-pack` dies, the fetch fails; the gateway then deletes the partial `objects/pack/tmp_*` files and answers "unknown". Core dumps are disabled on that process (`RLIMIT_CORE = 0`, the image allows unlimited core files by default). Chosen over watching the folder size: no polling, no race, enforced by the kernel on every child. Tested with a lowered bound (64 KiB against a 400 KB commit): error, no `tmp_*` file left, no git process left; the same test passes in the real image (Alpine 3.22, git 2.50, busybox), three runs.
- Residual cost: a G whose history has dates after H's but is unrelated, or a merged branch with recent dates, is fetched until one of the three bounds stops it; the temporary repository is deleted at the end of the push.
- This fetch disappears with the local reference repository (lot R3 of the study, PR #90): the ancestry is then read in the local copy, without any transfer.

### 4. A failed or interrupted write call is a write attempt

An error of `Work::output` (timeout, spawn failure) used to end the push with a 502 although the upstream may have applied the write. It now counts as a failed write without an upstream answer and goes through the same read-back.

### 5. The view check becomes an alert and a warning — **to be validated by Antoine** (plan §6, decision 4)

After an accepted push, the gateway recomputes the identity's view of the written commit C (the view josh computes at C, not at a later tip). If it is not the client's commit (for example a push that changes the author's own rights), it logs `ALERT: push written but the identity's view of the written commit is not the pushed commit` and sends the fixed line `git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run git pull --rebase before your next push`. If the view cannot be computed, only a warning log. The alternative left to Antoine: answer "unknown" in that case instead of success with a warning.

### 6. Messages, logs and security

- Every line sent to the client is a constant (`OUTCOME_UNKNOWN`, `UNKNOWN_REASON`, `VIEW_DIFFERS`); no upstream or josh text reaches the client (SEC-25, T-FUITE-04).
- Logs at warn level carry no free-form upstream text: failures of the read-back and of the ancestry check log a fixed phrase; the detail goes to debug level after `mask_credentials`.
- Nothing changes before the write: the permission checks (steps 2 to 8), the replay onto H and the write itself are untouched. The read-back only reads the branch tip and commits of the unfiltered history, with the service credentials already used for the write, in the replay repository.
- An "accepted" answer requires the upstream tip to contain the gateway's own C, which can only exist after all checks passed.
- Josh never forces the write (needed by the "moved → refused" row): in josh-proxy r26.08.28, `upstream.rs:482` forces only for a non-normal push mode or the `force` push option; the mode is normal for `refs/heads/main` (`josh-changes/src/stacked.rs:23-49`, only `refs/publish/for` changes it), and the gateway sends no push option (it refuses the client's and passes none). Observed on the load suite stack: a push on a moved `main` is rejected `non-fast-forward`. This does not make the write conditional on H in general (issue #91): if another path forced `main` upstream, the row would rely on that hypothesis.
- Refusal code: the specification names it `amont`; the code currently prints `upstream` (`Code::Upstream`), as for every other `amont` refusal of `controle-push`. This change does not touch that label.

### 7. Service token refused by the upstream — **to be validated by Antoine** (decision 3.3)

When the upstream answers the write with HTTP 401 or 403 (service token refused), josh relays no status line for `main`. Two options:

- **"unknown" (retained, implemented)**: the push follows the read-back like any failed write without a status line; the gateway logs the fixed alert `ALERT upstream configuration: service token cannot write to upstream repository` and evicts the token (`upstream_denied`), so the next push gets a fresh one. Reason: the 401/403 text comes from josh's own `git push`, relayed among other josh and git lines; nothing in it proves that no write reached `main` (josh may retry or have written before failing), and the specification forbids a refusal without the upstream's status line. Cost: the client waits up to 10 s and reads "unknown" instead of a clear cause.
- **Clear refusal ("contact the administrator")**: clearer for the client, but it rests on a text that does not prove the write was not applied.

The direct write to GitHub of lot R3 (PR #90) removes the ambiguity: the gateway then gets GitHub's HTTP status itself, a 401/403 proves that nothing was written, and a clear refusal becomes safe.

## Alternatives considered

- **Keep the view check as the acceptance criterion** (the previous rule): rejected. The view is derived data computed through josh, which may be stopping or slow exactly when the write's answer was lost; it turned written pushes into refusals (incident of December 11). The upstream tip is the primary fact; the view only matters for the client's next fetch, hence a warning.
- **Refuse when the write failed and the tip is still H** (whatever the failure): rejected; without an upstream answer, josh may still be pushing, and a client told "refused" could find its commit upstream.
- **Trust the exit status of the write call when the read-back fails** (accept when josh said ok): rejected for now, to follow the requirement added by `add-load-robustness-requirements` ("cannot be read back → outcome unknown"). The status of josh is exactly the signal that proved unreliable. To be reconsidered by Antoine if "unknown" proves too frequent after lot 3.
- **Accept only a tip exactly equal to C**: rejected; two pushes can run at the same time, and a push written right after C would turn C's outcome into "unknown" although it is written.
- **Ancestry by an unbounded fetch of G**: rejected; a G outside H's history could make josh send the whole history.
- **Ancestry by `--depth=100`** (previous version): rejected after measurement, it also brings up to 99 commits below H with their content (490 objects instead of 3 for G = H + 1).
- **Partial fetch (`--filter`)**: rejected, josh-proxy ignores it.
- **An upstream refusal recognized by a keyword anywhere in the output** (previous version): rejected; josh mixes git, josh and upstream text, and the same keywords appear when josh fails after the upstream applied the write.
- **Refuse after a single read of H**: rejected; one stale read would turn a written commit into a refusal.
- **Treat any G other than H and C as "main moved"**: rejected; a stale read older than H would become a refusal.
- **Read the upstream directly (`git ls-remote` with the service token) instead of through josh**: deferred to lot 3 (head service, plan §6 decision 9). Through josh, a read-back during a shutdown fails while josh is gone, which yields "unknown" rather than "accepted" in F2; still never a false refusal.
- **Longer budget (30-60 s), or a floor for the ancestry check beyond the budget**: rejected; the client stays blocked, and a host cuts silent pushes after 5 min (#85). 10 s in all covers a josh restart race without holding the client long.

## Risks

- During a shutdown, F2 depends on the shutdown order (lot 1, #84): josh stopped at the same time as the gateway makes the read-back fail, and the client gets "unknown" (truthful). With lot 1, josh outlives in-flight pushes and the answer becomes "accepted".
- An unexplained write failure now answers "unknown" after up to 10 s instead of a refusal; the client is told to `git fetch` before retrying.
- A tip read back more than 100 commits past H, a merge of a branch forked below H, or history with dates older than H answers "unknown".
- A service token refused by the upstream answers "unknown" after 10 s instead of "contact the administrator" (section 7, decision 3.3).
- The service token eviction rests on keywords searched in the whole error output of the push (logic older than this change, only moved into `evict_refused_token`). A person allowed to push could trigger it with a text they control that the upstream echoes back (for example a file path quoted by a GitHub protection): the effect is limited to a false alert and a token renewal, no one else's push is refused, and repetition is slowed by the per-person push rate limit. Disappears with the direct write to GitHub of lot R3 (PR #90), which reads the HTTP status itself.
- Each new read-back within the 10 s budget fetches again, up to 50 MiB each time: disk use stays bounded (partial packs deleted between attempts), but network transfer can reach several times 50 MiB in the worst case. Also disappears with lot R3.
