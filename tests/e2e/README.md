# End-to-End Test Harness: Rust Gateway in Front of josh-proxy

This harness runs the gateway from `server/` (`git-acl-gateway` binary), built
as-is, in front of a hardened `josh-proxy` and a real upstream Git server. `git`
clients only talk to the gateway using their identity; **no filter is written in
the tests**: the gateway computes it from the repository's permission files.

```bash
tests/e2e/run.sh            # all scenarios (~5 minutes, + 1-2 minutes compilation on first run)
tests/e2e/run.sh 04 08      # only the listed scenarios
tests/e2e/explorations.sh   # open questions on josh (GraphQL, filters, freshness), without gateway
tests/e2e/run-core.sh       # the 83 scenarios from SCENARIOS.md (core module), ~4 minutes
tests/e2e/run-core.sh L05 X04   # only the listed scenarios
```

**`core` harness (`run-core.sh`, `core/`)**: each scenario in [`SCENARIOS.md`](SCENARIOS.md)
starts from the reference dataset (§2, "without `@all`" variant for L03, L08, A05) reloaded into a
local Git upstream, and checks two things: what the `git` client sees (output, exit code, files,
history) and the upstream state (HEAD, trees, branches, linear history). Gateways are run on the
host in `IDENTITY_PROVIDER=dev` mode (one main gateway, one with a 1 MiB per-file limit for X12,
one behind a relay that mutates upstream just before writing for X15/X16); josh and upstream run in the
`gitacl-core` Docker project, torn down at the end unless `KEEP=1`. Between scenarios, josh's
internal packs are repacked at the soft threshold of 20 and gated at the hard threshold of 28 (josh r26.08.28 stops reading its repo past 32 packs). A routine repack keeps `/ready` at 200 while valid readiness state remains fresh. Logs:
`tests/e2e/.work/core/gateway-*.log`.

Exit code: 0 if all MUST HOLD properties hold; 1 otherwise; 3 if the environment
fails to start. `STRICT_OBSERVATIONS=1` also returns 4 when an observation
changes. Spec DEVIATIONS are counted separately and never cause a failure.

Prerequisites: `bash`, `git`, `docker compose`, `curl`, `perl`, `python3` (relay for scenario 12)
and `jq` for `explorations.sh`.
Everything started by the harness (Docker project `gitacl-e2e`, directories under `tests/e2e/.work/`)
is destroyed on exit. `GITACL_E2E_PROJECT=<name>` changes the Docker project name and built image
names (upstream, gateway): two harnesses can run concurrently on the same machine.

> **Identity (December 9, 2026)**: harness gateways run in `IDENTITY_PROVIDER=oidc`
> in front of a simulated identity provider (`idp` service, HTTPS, RSA keys generated at startup);
> each identity is presented as a signed token in the password field (`token_for`, `gw_url`,
> `basic_as` in `lib/e2e.sh`, single place to change). Scenario 02: 37/37 held on Étienne's
> code (`263aeea`), 4 provider-outage cases logged as deviations (401 instead of 503,
> `/ready` 200 during outage). **Scenario 13 WIP**: fails since switching to `oidc`
> (clones denied), removed from default list; `run.sh 13` still runs it.
> `GITACL_E2E_PROJECT=<name>` changes the Docker project name to run two harnesses concurrently.
> The local proxy harness mode (`run.sh up|proxy-test...`, `proxy-cases/`) remains in `IDENTITY_PROVIDER=dev`.

## Setup

| Service | Role | Reachable from host |
|---|---|---|
| `upstream` | Upstream Git server from `tests/phase0` (lighttpd + `git http-backend`), repository `private/depot`, service account `svc` | no |
| `josh` | `josh-proxy` `r26.08.28` pinned by digest, hardened (three `uploadpack.*SHA1InWant` settings set to false) | no |
| `passerelle` | Rust gateway compiled from `server/` (`passerelle.Dockerfile`, Rust image pinned in `versions.env`) | yes, `127.0.0.1`, Docker-assigned port |
| `josh-vanilla`, `passerelle-vanilla` | Same gateway in front of stock josh without the three settings, for scenario 09 only: the gateway refuses to start | gateway only (while running) |

The gateway runs with its default settings (`main` branch), except
`GITACL_REPO=private/depot` and the upstream service token.

## Dataset

Written in the format the gateway actually reads (`docs/permissions-spec.md` v2):
`@all` is `.org/groups/all.yaml`, and each file carries a unique marker.

| Identity | Permissions | Expected view |
|---|---|---|
| `etienne` | repository admin (`admin` in the root `.permissions`, ADR-019; no override in closed folders) | everything except `rh/direction/` (`inherit: false`, doesn't grant him) |
| `alice` | `@all` + `@dev` | everything except `rh/direction/` |
| `carole` | `@all` + `@rh` + `@rh-directors` | everything |
| `claire` | `@all` + `@rh` | everything except `rh/direction/` |
| `bob` | `@dev` only, outside `@all` | `company-brain/` and `dev/` |
| `agent-brain` | named in `company-brain/.permissions` | `company-brain/` |

## Conventions

- **MUST HOLD**: what the gateway plan (`docs/plan-passerelle-fetch.md`, `server/README.md`) promises. Any failure fails the harness.
- **OBSERVATION**: behavior observed beyond what is promised, recorded with its value.
- **SPEC DEVIATION**: difference from the MVP spec (`openspec/changes/mvp-phase-1/`), recorded as-is, never patched over or hidden.

## Scenarios and Results (December 9, 2026, after `server/` fixes)

| # | What is verified | MUST HOLD | Obs. | Deviations |
|---|---|---|---|---|
| 01 | Six identities: exact view, no hidden objects, hidden blob denied by SHA | 17/17 | 2/2 | 3 |
| 02 | Missing or empty identity -> 401; unknown -> 403; password ignored | 5/5 | 2/2 | 4 |
| 03 | Invalid permission file at HEAD: 503 for everyone, `/ready` 503, reason logged; self-recovers after fix | 13/13 | 0/0 | 0 |
| 04 | Grant then revocation: applied on the very next request; nothing prior to grant; existing clone fast-forwards after grant | 10/10 | 0/0 | 0 |
| 05 | josh and upstream not published; forged filter or commit -> 404; only `HEAD` (-> `main`) and `main` advertised, in v2 and v0; neither branch nor tag served, even to a repository admin | 19/19 | 0/0 | 0 |
| 06 | No-op fetch: nothing received; first-pass latency | 6/6 | 1/1 | 0 |
| 07 | `git push`: accepted where identity has write (repository admin everywhere except closed folders that don't grant him), denied elsewhere and off `main` without leak; linear upstream | 15/15 | 0/0 | 0 |
| 08 | Commit that adds a secret and closes its directory: never served with old rules, even when cloning immediately (6 v2/v0 clones, 1 fetch) | 7/7 | 0/0 | 0 |
| 09 | `server/` instructions: hardened josh everywhere; gateway in front of unhardened josh refuses to start | 8/8 | 1/1 | 0 |
| 10 | Clone HTTP sequence: every request to josh pinned to the same HEAD; query interface called twice (HEAD, permission history) | 5/5 | 1/1 | 0 |
| 11 | v2 and v0 protocols: `ls-remote`, `clone`, `clone --depth 1`, `fetch`, `fetch --depth 1`, `pull`, compressed request (gzip) | 20/20 | 0/0 | 0 |
| 12 | `main` advances between advertisement and object fetch of a clone (v2, v0) or fetch: succeeds with advertised view, nothing beyond permissions | 15/15 | 0/0 | 0 |
| 13 | Real repository `etdej/git-acl-demo` (`a98ef33`): views for 6 roles (`etienne`, `alice`, `bob`, `claire`, `carole`, `julien`), auth rejections (401/403), 4 denied pushes with no leaks and unchanged upstream | 85/85 | 0/0 | 0 |
| 20 | Time cutoff: four grants and two revocations, five clones checked commit by commit (names, contents, messages) against a hand-written oracle; other users' views unchanged; plain fetch after a grant; timings | 29/29 | 0/0 | 0 |

Exit code 0. Seven spec deviations remain recorded (01, 02): identity,
`@all`, `.org/`, agents, uppercase, trailing slash on exclusions.

Before time cutoff (same date, gateway at commit `6c9d3cb`): 04 showed
history prior to grant (recorded deviation); 20 failed (21/29): 32 unreadable
paths shown to claire and bob, claire's fetch forced after a grant.

Before fixes (same date, gateway at commit `574646b`): 03 kept old rules
(4/4 held, deviation recorded); 05 advertised all branches and tags;
08 served the secret during the 5s cache window; 09 served a hidden blob
in front of unhardened josh; 11 and 12 did not exist. Twelve recorded
deviations instead of eight.

### Key Takeaways

1. **One commit per request (08, 10, 12).** The gateway reads HEAD `H` once per request (josh query interface), loads rules for `H` via the pinned URL `...@H:[::**/.permissions,::.org/].git`, and relays to `...@H<filter>.git`. A commit that adds a file and closes its directory is never served with previous rules, even when cloning immediately.
2. **Single branch (05, 11).** The gateway rewrites josh's advertisement (`HEAD`, `refs/heads/_<H>`) into `HEAD` -> `refs/heads/main` and `refs/heads/main`; it speaks v0 to josh and to the client, and a v2 client falls back to v0.
3. **`main` moving during a clone (12).** Object requests are served at the commit advertised to that identity, with its rules: the clone succeeds with the advertised view; the next fetch receives the new one.
4. **Invalid rules (03)**: 503 for everyone and `/ready` 503 until the commit that fixes them; no fallback to previous rules.
5. **Hardened josh (09)**: the `server/` guide and test harden it; the gateway refuses to start in front of a josh advertising `allow-tip-sha1-in-want` or `allow-reachable-sha1-in-want`.
6. **Time cutoff (04, 20).** No commit in a view exposes a path the user could not read at that commit, or cannot read at HEAD. The gateway reads permission history at `H` through josh's query interface (original commit IDs of only the commits changing permissions) and builds a per-period filter, e.g. for claire (20): `:~(history="no-splice")[:rev(<G3:exclude[::dev/,::rh/direction/],<G4:exclude[::dev/],_:nop)]`. A user with no permission changes keeps the simple filter: same commit IDs, existing clones advance with a plain fetch. A grant adds only one commit to the user's view (fast-forward fetch, 6 objects in 20).
7. **Remaining open items**: password not checked (02); format deviations (01, 02); files moved out of a protected directory (D28, D29); commit message touching both a visible path and a hidden path remains visible.

### Clone Sequence (Scenario 10)

1. Client -> gateway: `GET /private/depot.git/info/refs?service=git-upload-pack`.
2. Gateway -> josh: `POST /~/graphql/private/depot.git` (`{ rev(at:"refs/heads/main") { hash } }`): HEAD `H`.
3. If rules for `H` are not cached, gateway -> josh: `git fetch` of `.../private/depot.git@H:[::**/.permissions,::.org/].git` (`GET .../info/refs`, then `POST .../git-upload-pack`).
3b. If permission history for `H` is not cached, gateway -> josh: `POST /~/graphql/private/depot.git` (`rev(at:H){rev(filter:<rules>){history(limit:5001){hash rev(original:true){hash parents{hash}}}}}`); historical states are read from step 3's fetch. If the user has boundaries, the gateway also checks via GraphQL that `main` has no merges after the oldest boundary (first-parent walk, cached across heads).
4. Gateway -> josh: `GET /private/depot.git@H<filter>.git/info/refs`; advertisement is rewritten (`HEAD` -> `main`).
5. Client -> gateway -> josh: `POST /private/depot.git@H<filter>.git/git-upload-pack`, at the `H` advertised to that identity (without re-reading HEAD).

Measured cost (06, small repo): `git ls-remote` 46 ms median when HEAD rules are cached, 81 ms when HEAD just changed (rules and permission history reloaded). Previously: 44 ms and 68 ms (and earlier still, 28-35 ms and 37-65 ms).

Time-cutoff cost (20, 16-commit repo, medians in ms, before = gateway at `6c9d3cb` on the same machine):

| Identity | Periods | First `ls-remote` after startup | Subsequent `ls-remote` | `clone` |
|---|---|---|---|---|
| alice | none | 113 (before 52) | 47 (before 48) | 156 (before 137) |
| bob | two | 56 (before 56) | 47 (before 48) | 144 (before 147) |
| claire | three | 58 (before 59) | 45 (before 53) | 146 (before 162) |

The first call after startup pays for loading permission history (once per HEAD, shared across all identities); afterwards the difference is within measurement noise.

## Explorations (`explorations.sh`)

josh published on `127.0.0.1` only for this script (`compose.explore.yaml`).

| Question | Answer |
|---|---|
| a. Original `main` HEAD | Unfiltered `git ls-remote`, or GraphQL `{ rev(at:"refs/heads/main") { hash } }` or `{ refs { name rev { hash } } }`: upstream commit ID. |
| b. Filter keeping only permission files | `:[::.org/,::**/.permissions]` (`::**/` matches all depths including root; `::*/` only one level). Also works with pinned `@<commit>` URL. Cost: 22 objects, 2 KiB (small repo); 5 objects, 0.4 KiB (bulk repo, rules in last commit only). |
| c. What GraphQL reads (`/~/graphql/<repo>`) | File text at a revision, with or without filter; file list; history with original IDs (`rev(original:true)`, `limit` required or only 1 entry); changed files (a rename = delete + add of same blob). `rev(at:"<commit>")` fails on a commit josh hasn't seen yet; `at:"refs/heads/main"` works. |
| d. Freshness | Each GraphQL request and each `info/refs` triggers an upstream fetch (no minimum interval); no background fetch without a request. A commit pushed upstream is visible on the next request. |
| e. Permission history with original IDs | One GraphQL query: `rev(at:"refs/heads/main") { rev(filter:":[::.org/,::**/.permissions]") { history(limit:N) { rev(original:true){hash parents{hash}} files{path text} } } }`. IDs match `git log -- .org .permissions '*.permissions'` upstream. |
| f. First-pass cost | GraphQL: 64 ms cold, 28 ms warm (small); 420 ms then 30 ms (bulk). Permission-view clone: 0.11-0.18 s. No-op fetch: 0.05 s. Gateway (06): see "Clone Sequence". |

## Local Proxy Harness Mode (`up`, `proxy-test`, `self-test`)

In addition to the 13 Docker scenarios above, `tests/e2e/run.sh` exposes subcommands to test a local proxy binary (`server/` via `--gateway`, or any binary via `--proxy-cmd` / `--proxy-url`) against the `etdej/git-acl-demo` repo loaded in the same `upstream` + hardened `josh` container (ports published on `127.0.0.1` only via `compose.dev.yaml`):

```bash
tests/e2e/run.sh up                                  # starts upstream (etdej/git-acl-demo) + josh and prints env vars
tests/e2e/run.sh proxy-test --gateway 01 02 04       # builds/runs server/ and checks client response + final upstream state
tests/e2e/run.sh proxy-test --proxy-cmd '<cmd>'      # hooks up a proxy binary in development (IDENTITY_PROVIDER=dev)
tests/e2e/run.sh inspect                             # HEAD, branches, history, and tree of upstream
tests/e2e/run.sh reset                               # resets upstream to commit a98ef33 from .cache/
tests/e2e/run.sh self-test                           # validates the harness end-to-end via passthrough_stub.py
tests/e2e/run.sh down [--purge-cache]                # stops containers and cleans up .work/
```

The 5 cases in `proxy-cases/` (`01` Alice visibility, `02` roles & 401, `03` allowed write, `04` denied write/collision/branch, `05` concurrent push + rebase) systematically check both the **response returned to the client** and the **final state of the upstream repository**. On the read-only `server/` gateway, `01`, `02`, and `04` pass; `03` and `05` validate push support.

## Load and Robustness Suite (`run-load.sh`, `load/`)

Reproduces the defects found by the stress test of December 11, 2026 (scenarios `A1`-`I1`) and
locks in what held (`J1`-`N1`), against the distributable image (`dist/`, production entrypoint)
in `IDENTITY_PROVIDER=dev`. Requirements: `openspec/specs/load-robustness/spec.md` (archived change: `openspec/changes/archive/2026-12-14-add-load-robustness-requirements/`).

```bash
tests/e2e/run-load.sh                          # quick profile (64 MiB repository, ~9 minutes)
tests/e2e/run-load.sh A1 F2                    # only the listed scenarios
LOAD_PROFILE=large tests/e2e/run-load.sh       # ~1.2 GiB, >= 100,000 files, adds I1 (~1 hour)
LOAD_IMAGE=git-acl-dist:ci tests/e2e/run-load.sh   # reuse a built image instead of building one
```

Setup (Docker project `gitacl-load`, torn down on exit unless `KEEP=1`): a local Git upstream
behind `load/relay.py`, an instrumented relay that adds latency (150 ms per request reproduces
the production numbers in front of GitHub: 2.0 s per no-op command, 31 commands per minute),
counts requests and bytes by kind, and injects write faults (holds or drops the upstream answer
after the write is applied). Each scenario starts a fresh gateway container; `load/gen-repo.py`
generates the synthetic repository (folders `f-NNN` with an owner and a reader each, heavy
`bulk-NN` folders, identities `admin`, `u01`..`uNN`, `wide`), with fixed dates and seed.

| Scenario | Checks |
|---|---|
| A1 | upstream operations and time per no-op command |
| B1 | 20 concurrent reads vs one read, upstream work vs number of clients |
| C1 | bytes read from josh-proxy for a 1 KiB push vs the author's view, push time, memory |
| D1 | `/ready`, refusals of extra pushes (503 + `Retry-After` in < 1 s) and reads while the push permit is taken |
| E1 | two simultaneous pushes on separate folders |
| F1, F2 | a push written upstream is never announced refused (dropped answer; SIGTERM during the write) |
| G1 | SIGTERM: read in flight completes, new requests refused, exit code 0 |
| H1 | longest silence seen by the client during a long push |
| I1 | reads after a new head under load not refused with "access rules unavailable" (large profile) |
| J1 | isolation of every identity's fetches and clones while others push and read |
| K1 | propagation of an accepted commit to another reader |
| L1 | cost independent of the history length (600 commits added) |
| M1 | restart: ready again, no accepted commit lost, full clone matches upstream |
| N1 | cold start: `/ready`, first clone of the `wide` view, full clone |

Outcomes: `PASS`; `XFAIL` when the scenario is listed in `load/known-failures.tsv` (scenario,
allowed reasons, issue) and fails only for those reasons; `XPASS` when a listed scenario passes;
`FAIL` for an unlisted failure or an unexpected reason. The suite exits 1 on `FAIL` or `XPASS`.
Each failure prints `FAIL[<reason>]` with the measured value and its bound; measures go to
`tests/e2e/.work/load/measures.tsv`, the summary to `results.md`.

- **A defect is fixed**: the scenario turns `XPASS` and the suite fails; remove its line from
  `load/known-failures.tsv` in the same pull request.
- **Adding a scenario**: write `ld_<ID>()` in `load/cases.sh` (start with `setup_test`, report
  with `fail_reason <token> <message>` and `measure`), with a header comment giving the defect, the
  measurement and the requirement; add the ID to `SMALL` or `LARGE` in `run-load.sh`; if it
  reproduces an open defect, add its line to `known-failures.tsv` with the issue.

In CI, the quick profile is split across the `e2e-load-1`, `e2e-load-2`, and `e2e-load-3` tasks of `ci.yml` (see [`docs/ci.md`](../../docs/ci.md));
the large profile is the manual workflow `load.yml` (profile and scenario inputs).

## Files

| File | Role |
|---|---|
| `compose.yaml`, `compose.explore.yaml`, `compose.dev.yaml` | Harness services; optional overrides for `explorations.sh` and local proxy harness mode |
| `passerelle.Dockerfile`, `versions.env` | Builds the gateway from `server/` using a pinned Rust image |
| `lib/e2e.sh` | Startup, dataset, `etdej/git-acl-demo` bundle, upstream writes, logs, `ecart`, scenario 12 relay; reuses `tests/phase0/lib/common.sh` |
| `lib/proxy_cli.sh`, `lib/proxy_harness.sh`, `lib/passthrough_stub.py` | Local proxy harness subcommands (`up`, `proxy-test`, `self-test`, `inspect`, `reset`, `down`) and client + upstream assertions |
| `lib/pause-proxy.py` | Local HTTP relay that holds the first object request of a clone long enough to write a commit upstream (scenario 12) |
| `scenarios/NN-*.sh` | Standard Docker harness scenarios `01` through `13`, runnable individually |
| `proxy-cases/NN-*.sh` | Local proxy harness cases `01` through `05` (visibility, writes, concurrency) |
| `run-load.sh`, `load/` | Load and robustness suite: instrumented relay (`relay.py`), synthetic repository generator (`gen-repo.py`), helpers (`lib.sh`, `metrics.py`), scenarios (`cases.sh`), expected failures (`known-failures.tsv`) |
| `run.sh` | Single entry point: scenarios `01`..`13` or proxy harness subcommands |
