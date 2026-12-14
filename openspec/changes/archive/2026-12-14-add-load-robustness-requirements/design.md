# Design

## Context

The stress test of December 11, 2026 ran one all-in-one instance on Railway in front of a GitHub repository of 1.3 GiB (150 folders, ~100,000 files, 47 to 1,000 commits since putting into service), with up to 100 simulated clients. Its measurements, used as the origin of every number below:

| | Measured on Dec 11 | GitHub direct | Proposed budget |
|---|---|---|---|
| No-op `ls-remote` / `fetch` | 2.06 s (p95 2.16) / 2.22 s | 0.7 s | p95 < 2 s |
| Incremental fetch | 3.2-3.4 s | ~1 s | p95 < 5 s |
| Throughput | 31 commands/min at any concurrency (p95 183 s at 100 clients) | ~1 s at every level | 20 concurrent reads within 3x a single read |
| One-commit push | 80-130 s, 3-4 GB | | p95 < 15 s, < 4 GiB per instance |
| Saturation (5 pushes/min) | 1/50 accepted, refusals 4-46 s, `/ready` silent 6.5 min | | refusal < 1 s with 503 + `Retry-After`, `/ready` < 1 s |
| Long push | cut after exactly 5 min of silence (Railway) | | data at least every 10 s |
| Propagation to another reader | 3.3-6.0 s | | < 10 s |
| Clone of the largest view (36 folders, 1 GiB) | 41-44 s | | ~22-folder view < 2 min |
| Restart / cold start | ready in ~1 min 40 s, no commit lost | | ready by itself, 600 s on the large profile |
| Server errors (5xx) outside saturation | several | 0 | 0 |

Origin of the budgets: the no-op, fetch and push budgets keep a margin over GitHub direct (0.7 s, ~1 s) while staying well under what was measured; 4 GiB is the memory of the instance used on Dec 11; 10 s of keepalive is well below the host limits (Railway closes a connection after 5 min without data and any HTTP request after 15 min); 2 min for a ~22-folder view is three times the 41-44 s measured for a larger view; 10 s of propagation keeps the measured 3-6 s with margin.

Goals: reproduce each defect locally and in CI, deterministically where possible; lock in what held; give each future fix a test that turns green. Non-goals: fixing the product (each defect has its issue, linked from `tests/e2e/load/known-failures.tsv`); measuring against the real GitHub or Railway.

## Technical choices

### 1. Instrumented upstream relay rather than the `local-git` backend alone or a real GitHub

The suite puts `tests/e2e/load/relay.py` between josh-proxy and a local Git server (and optionally between the gateway and josh-proxy, and between the client and the gateway). It adds a configurable latency per request, counts requests, bytes, requests in flight and the longest silence by request kind, and injects write faults: it lets the upstream apply a push, then holds or drops its answer.

- Rejected: the `local-git` backend alone. The upstream answers in a millisecond, so the defects that come from the number of round trips (A, B, I) are invisible, and nothing can make a write succeed while its answer is lost (F).
- Rejected: a real GitHub repository. Needs a secret and network in CI, results depend on GitHub, and a 1 GiB repository per run is slow and costly. The project rule is no secrets in CI.
- Calibration: 150 ms per upstream HTTP request reproduces the production numbers with the current code: 2.0 s per no-op command, 31 commands per minute with 20 clients (A1, B1).

### 2. Deterministic counters first, times only with a wide margin

Each scenario asserts first on what does not depend on the machine: upstream Git operations per command (A1, B1, L1), bytes read from josh-proxy per push compared to the author's view (C1), HTTP status and `Retry-After` of refusals (D1), longest silence seen by the client (H1), commit present upstream versus client exit code (F1, F2), folders and markers received (J1).

Where a time remains (A1, B1, C1, D1, K1, L1, N1), its bound sits far from both the current value and the value a fix would give, so that machine noise cannot flip the result: a no-op command must take at most 1.0 s under the calibrated latency (current 2.0 s; one round trip of three requests is ~0.5 s); 20 concurrent reads within 3x a single read plus 0.5 s (current 20x); `/ready` and refusals under 1 s (current 7-11 s). Over three local runs, the measured times varied by less than 5 %.

- Rejected: stopwatches alone. They flip with the CI runner's load and do not say which part is slow.

### 3. Strict expected failures rather than disabled tests or a red CI

`tests/e2e/load/known-failures.tsv` lists each scenario that reproduces an open defect, its allowed failure reasons and its issue. Each scenario reports stable reason tokens (`FAIL[<reason>]`). The suite is green when every listed scenario fails for listed reasons only (XFAIL) and every other scenario passes; it is red when a listed scenario passes (XPASS: remove the line with the fix) or fails for another reason, and for any unlisted failure.

- Rejected: disabled or skipped tests. Nobody notices when they start passing or fail for a new reason.
- Rejected: a red CI until the fixes land. It would block every pull request or teach people to ignore the job.
- Rejected: `continue-on-error` or `|| true`. Forbidden by the CI invariants (`tests/ci/verify-dist-and-workflows.sh`) and hides regressions.

### 4. Synthetic repository with two profiles

`tests/e2e/load/gen-repo.py` builds the repository with `git fast-import`, fixed dates and a seeded generator (same commit identifiers on every run): folders `f-NNN` each written by one identity and read by the next one (so propagation and isolation have an exact oracle), heavy `bulk-NN` folders visible only to `wide` and the super-admin (so the repository is big while most views are small), an identity `wide` that reads ~22 folders and the bulk data (the largest view measured on Dec 11).

| Profile | Folders | Files | Size | Identities | Where |
|---|---|---|---|---|---|
| small | 40 + 2 bulk | ~940 | 64 MiB | 20 + `wide` + `admin` | every pull request |
| large | 150 + 8 bulk | ~106,000 | ~1.2 GiB | 24 + `wide` + `admin` | manual workflow |

The large profile has the order of magnitude of the Dec 11 repository (150 folders, ~100,000 files, 1.3 GiB). The small one keeps the same shape at a size where generating it takes 3 s and a scenario under a minute. Rejected: a copy of the real repository (real people's data); a hand-written fixture (cannot reach the large size).

### 5. Production image and fresh container per scenario

Each scenario starts the distributable image (`dist/`, production entrypoint, hardened options of the security suite: read-only root, tmpfs, no capabilities, unprivileged user) on a fresh container after reloading the dataset upstream. Scenarios are independent and can be run alone. C1 runs the image in composed mode in front of a separate josh-proxy, only to count what the gateway reads from josh-proxy.

- Rejected: a gateway built from `server/` on the host (what `run-core.sh` does). Defects G and N live in `dist/entrypoint.sh`.

### 6. CI split

- Every pull request that touches `server/`, `cli/`, `dist/` or `tests/` (flags `rust` / `dist` of `ci.yml`): quick profile, all scenarios but I1, ~9 min, reusing the image already built by the job (`git-acl-dist:ci`).
- Manual workflow `load.yml` (`workflow_dispatch`, profile and scenario inputs): large profile with I1, ~1 h of runner time.
- No nightly schedule: the repository is private on a plan with a monthly Actions minutes quota, already being cut down (pull request #76); a nightly large run would cost ~30 h of runner time per month. Adding a `schedule:` trigger to `load.yml` is a one-line change if the maintainer wants it.
- I1 is not in the quick profile: it needs ~2 min of saturation by 60 clients and would push the quick profile over 10 min.

### 7. No test hook in the product

No change to `server/`, `cli/` or `dist/`: every fault is injected at the network edge (relays) or by signals (`docker kill -s TERM`, `docker restart`).

### 8. Defects not reproduced exactly

- I: the Dec 11 log line `rules loading timed out` (loading lock, 150 s) is not reproduced; under the same load the rig hits first the 60 s timeout of the head request to josh-proxy. Same queue, same 503 `access rules unavailable` for the user; I1 asserts on that message and records which log line appeared.
- C: the 3-4 GB of memory need the large profile; the quick profile asserts on bytes read and time.

## Open product decisions (for the maintainer)

1. E1: two pushes on separate folders. Option a: the gateway replays the later push on the new head (both accepted, the requirement proposed here; changes the `controle-push` scenario "two simultaneous pushes", which today refuses). Option b: keep the refusal but make it fast (seconds, once the push cost is fixed). Option c: queue pushes on the server side (one at a time, waiting rather than refusing; bounded by the host's 15 min request limit).
2. F2: wording and exit code of the "push outcome unknown" message.
3. H1: keepalive interval (10 s proposed).
4. D1: number of concurrent pushes and the `Retry-After` value under saturation.
5. Every budget of the table above, in particular no-op p95 < 2 s, incremental fetch p95 < 5 s, push p95 < 15 s, view clone < 2 min, 0 server errors, memory < 4 GiB.
6. A nightly run of the large profile, against its Actions minutes cost.
