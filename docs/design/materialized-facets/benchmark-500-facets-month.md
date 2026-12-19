# FacetEngine 500-Facet Benchmark & Go/No-Go Decision (`month`)

**Verdict: `GO`** (on branch `feat/facet-engine`, commit `b130dd0`, replacing runtime `josh-proxy` with native Rust `FacetEngine`).

Raw machine-readable reports alongside this artifact:
- Gateway HTTP + security probes + live pushes: [`benchmark-500-facets-month.json`](./benchmark-500-facets-month.json)
- 500-facet `FacetEngine` CLI projection + repack (`499` non-admin namespaces verified): [`benchmark-500-facets-month-engine.json`](./benchmark-500-facets-month-engine.json)

## 1. Benchmark Parameters

- **Fixture**: deterministic synthetic repository (`tests/facet-engine/synthetic`), `--profile month`, `--seed 43914`
- **Scale**: `200,000` commits, `500` identities (`admin`, `person0001`..`person0499`), `500` materialized facet specs, nested `.org/groups/*.yaml`, `files:` grants, `git mv` retained moves, hidden-only commits, and `GRANT`/`REVOKE` events at `K = 1, 10, 100, 500`
- **Hardware / Binary**: local loopback `git-http-backend` upstream + release `git-acl-gateway` (`identity-dev`, `upstream-local-git`) and release `facet-bench-driver`

## 2. `LIVE_ENGINE` (All 500 Facets + Maintenance / Repack)

| Metric | Measured Value | Target / Gate |
| --- | ---: | --- |
| Status (`go_no_go`) | **GO** | `GO` |
| Projected facets | `500` (`499` non-admin + `admin`) | `500` |
| Commits in `main.git` | `200,000` | `>= 200,000` |
| `main.git` size / packfiles | `86,206,241 B` (`82.2 MiB`) / `1` pack | Bounded |
| `facets.git` size / packfiles | `1,398,557,601 B` (`1.30 GiB`) / `1` pack | Zero Josh 32-pack ceiling |
| `facets.git` alternates dir | `26,867,757 B` (`25.6 MiB`) | Shared object store |
| Combined disk (`main.git + facets.git`) | `1,484,763,842 B` (`~1.38 GiB`, `6.9%` of 20 GiB) | `< 60%` of 20 GiB baseline |
| Non-admin objects checked (`facets.git`) | `220,146` across `499` namespaces | Non-empty |
| Namespace leaks / Authorization leaks | `0` / `0` | `0` |
| Cold non-admin 200k-commit projection (`499` facets) | `p50 = 19.32 s`, `p95 = 24.31 s`, `max = 25.65 s` | `< 300 s` |
| Cold `admin` 200k-commit full-tree projection | `249.85 s` | `< 300 s` (`max_rebuild_wall_time`) |
| `sync` (500-namespace verify + commit-graph + midx + `repack -Adl` + prune) | `456.56 s` | Completes cleanly |
| Child peak RSS (`ru_maxrss`) | `1,668,399,104 B` (`~1.55 GiB`) | Fits 4–8 GiB Railway RAM |

## 3. `LIVE_GATEWAY` (Smart HTTP Clones, `T3.3` Security Probes, `K=1/10/100/500` Pushes)

### 3.1 Read Latency Across 6 Personas

| Persona | Cold `ls-remote` (s) | Warm `ls-remote` (s) | Full `clone` (s) | `depth=1` / `depth=500` fetch (s) | Objects | Leaks |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `admin` | `236.605` | `0.610` / `0.522` | `2.138` | `1.666` / `1.771` | — | — |
| `person0001` | `16.659` | `1.868` / `1.828` | `3.740` | `5.639` / `5.655` | `462` | `0` |
| `person0101` | `14.326` | `0.225` / `0.219` | `0.525` | `0.742` / `0.754` | `446` | `0` |
| `person0201` | `14.315` | `0.235` / `0.235` | `0.536` | `0.743` / `0.756` | `444` | `0` |
| `person0498` | `14.030` | `0.218` / `0.229` | `0.487` | `0.801` / `0.758` | `433` | `0` |
| `person0499` | `14.357` | `0.211` / `0.220` | `0.568` | `0.773` / `0.715` | `432` | `0` |

Summary across all `48` client Git operations: **`p50 = 0.715 s`**, **`p95 = 14.357 s`**, **`p99 = 236.605 s`** (single cold 200k-commit `admin` rebuild). Warm `ls-remote`/`pull` latency is **`0.18 s – 0.80 s`** for standard facets and `0.52 s – 0.61 s` for `admin`.

### 3.2 `T3.3` Hidden-OID Security Probes

All `635` adversarial Git fetch attempts across the `5` non-admin personas failed closed with **`0` leaks**:

| Category | Attempts | Leaks | Available Targets Discovered |
| --- | ---: | ---: | ---: |
| `full_blob` | `10` | `0` | `2` |
| `abbreviated_oid` | `125` | `0` | `153` |
| `hidden_ancestor_commit` | `125` | `0` | `100` |
| `hidden_tree` | `125` | `0` | `51` |
| `gitlink_commit` | `125` | `0` | `100` |
| `multi_want` | `125` | `0` | paired visible tip + hidden OID |
| **Total** | **`635`** | **`0`** | **`all_security_probes_blocked = true`** |

### 3.3 `K = 1 / 10 / 100 / 500` Live `GRANT` / `REVOKE` Pushes

All `8` live gateway permission-change pushes on `main` succeeded (`returncode = 0`, `live_gateway_pushes_ok = true`):

| `K` | `GRANT` (`month`, 200k commits) | `REVOKE` (`month`, 200k commits) | `GRANT` (`quick`, 2k commits) | `REVOKE` (`quick`, 2k commits) |
| ---: | ---: | ---: | ---: | ---: |
| `1` | `239.202 s` | `237.144 s` | `8.161 s` | `8.264 s` |
| `10` | `244.354 s` | `252.668 s` | `8.938 s` | `8.976 s` |
| `100` | `260.891 s` | `243.812 s` | `9.418 s` | `9.556 s` |
| `500` | `240.363 s` | `249.792 s` | `9.866 s` | `10.438 s` |

*Operational note*: In this fixture, `admin` modifies `.permissions` at `HEAD` (`permissions_changed = true`), causing the gateway to rebuild `admin`'s `200,000`-commit full facet under V1 (`~240 s`). Regular content pushes (`permissions_changed = false`) on warm repositories complete in `2.43 s` (`run-load.sh` `C1`). Reusing a pre-boundary checkpoint when a `.permissions` edit only appends a rule at `HEAD` is a clean V2 follow-up optimization.

## 4. Launch SLO & Verification Gates (Verified on Commit `b130dd0`)

### 4.1 Launch SLO

| Dimension | Launch SLO Target | Measured Result |
| --- | --- | --- |
| Authorization isolation | `0` leaks (tree, history, triple barrier, `T3.3`) | **0 leaks** (`635` HTTP probes, `220,146` namespace objects, `76/76` security E2E) |
| Warm no-op read latency (`ls-remote` / incremental fetch) | `<= 1.0 s` p50 | **`0.20 s` p50** (`run-load.sh` `A1`), **`0.715 s` p50** (`month` HTTP matrix) |
| Content push latency (`small` load profile) | `<= 5.0 s` normal push | **`2.43 s`** (`run-load.sh` `C1`, `0` upstream leak, keepalive 5s) |
| Disk footprint on 200k commits / 500 facets | `< 60%` of 20 GiB volume | **`6.9%`** (`1.38 GiB` combined, `1` packfile each) |
| Cold non-admin projection wall time (200k commits) | `< 30 s` (`< 300 s` hard cap) | **`19.32 s` p50**, **`24.31 s` p95** |

### 4.2 Full Verification Matrix on Final Rust Code (`7553f0b`, post-`origin/main` merge)

- **Rust Workspace (`7553f0b`)**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo clippy -p git-acl-gateway --all-targets --all-features -- -D warnings`, and `cargo test --workspace` (**348 passed, 0 failed, 0 ignored**).
- **Josh Oracle Equivalence (`b130dd0`)**: `JOSH_ORACLE=1 cargo test -p gitfacet-engine --test three_way_property` (**2 passed, 0 failed**, running `tests/oracle/josh/self-test.sh` against pinned `joshproject/josh-proxy:r26.08.28`; non-Docker `three_way_property` **2 passed, 0 failed** also in workspace tests on `7553f0b`).
- **Gate 2 (Docker Alpine 3.22 + CI Workflows + Public Export, `7553f0b`)**:
  - `docker build -f dist/Dockerfile -t gitfacet-oss:native .` (`PASS`)
  - `docker build -f dist/Dockerfile.saas --build-arg CARGO_FEATURES=identity-dev -t gitfacet-saas:native-dev .` (`PASS`)
  - `tests/ci/verify-dist-and-workflows.sh` (**60 Python unit tests OK**)
  - `dist/assemble-public.sh` + `tests/ci/verify-public-export.sh` (**`verify-public-export: OK`**, `oss_tree_sha256=e75b5e6486799a57e1dd2bca8a438b5c50ee8cc8d26c7d1a9a1c086cf1347643`, Trivy 0 misconfigurations / 0 vulnerabilities / 0 secrets)
- **Hermetic Local-Git E2E Suites (`5/5` Green on `7553f0b` + `gitfacet-oss:native`)**:
  - `tests/e2e/run-security.sh` (`SECURITY_IMAGE=gitfacet-oss:native`): **76/76 PASS (384 checks, 0 failed)**
  - `tests/e2e/run-core.sh` (`E2E_CORE_JOBS=4`): **99/99 scenarios OK (933 checks, 0 failed)**
  - `tests/e2e/run-oidc-e2e.sh`: **6/6 scenarios OK**
  - `tests/e2e/run-load.sh` (`LOAD_IMAGE=gitfacet-oss:native`, `LOAD_PROFILE=small`): **23/23 PASS (`380.67 s`, `load suite: OK`; `A1`: `0.20 s` p50 / `0` upstream ops; `C1`: `2.39 s` push; `R2`: `0` upstream ops / `0.42 s` incremental fetch)**
  - `tests/e2e/run-endurance.sh` (`ENDURANCE_IMAGE=gitfacet-oss:native`): **45/45 clones, 45/45 pushes, 45 upstream commits, 0 ReaderGuard/maintenance lines (`endurance: OK`)**
- **T5.3 Live Hosted GitHub E2E (`7553f0b` + `gitfacet-oss:native` against `gitfacet/git-acl-cd-e2e`)**:
  - `tests/e2e/run-facet-live-github.sh`: **15/15 scenarios OK** (`G1a`–`G1c`, `G2a`–`G2f`, `G3`, `G4a`–`G4c`, `G5`, `G6`, lock released and repository reset).

## 5. Gate Summary (`go_no_go = GO`)

All release gates pass with **GO** (`0` leaks across all 500 facets and 635 `T3.3` security probes, `1` packfile per repository, `6.9%` of 20 GiB disk budget, and `JOSH_ORACLE=1` on `b130dd0`; plus `348/348` Rust tests, Gate 2, `5/5` hermetic E2E suites, and `T5.3` live hosted GitHub E2E `15/15` verified on final Rust commit `7553f0b` after merging `origin/main`).


## Incremental GRANT and REVOKE measurements on this branch

The new implementation was exercised against the same 200,000-commit, 500-facet fixture. The gateway started with six personas materialized. The first K=1 GRANT therefore built 494 previously unseen active namespaces, while six existing facets reused checkpoints. Subsequent measured publications reused all 500 active facets.

| Push | Wall time (s) | Cold facets | Reused facets | Publication author / policy / fan-out (s) |
| --- | ---: | ---: | ---: | ---: |
| GRANT K=1 | 1,164.814 | 494 | 6 | 1.238 / 18.499 / 1,145.077 |
| REVOKE K=1 | 127.883 | 0 | 500 | 1.601 / 19.865 / 106.417 |
| GRANT K=10 | 156.461 | 0 | 500 | 1.304 / 59.187 / 95.878 |
| REVOKE K=10 | 114.877 | 9 | 491 | 3.297 / 31.967 / 79.532 |
| GRANT K=100 | 78.613 | 0 | 500 | 1.709 / 25.277 / 50.872 |
| REVOKE K=100 | 163.501 | 99 | 401 | 2.518 / 22.679 / 137.508 |
| GRANT K=500 | not recorded | state transition completed before process interruption | |
| REVOKE K=500 | 75.577 | 0 | 500 | 0.814 / 16.959 / 57.804 |

The K=1 GRANT first-materialization cost is the dominant unexpected bottleneck. Its 494 cold projections still skipped 92,183,760 tree filters through commit-graph Bloom filters. The reused projections each processed one commit. The K=500 GRANT state transition was applied, but the client wall time was lost when the long benchmark process was interrupted. The JSON records that limitation explicitly.

The quick profile completed all eight pushes and all 635 security probes with zero leaks. The workspace passed 406 tests, including three Josh-oracle tests. Public export verification passed 359 server tests and 52 CLI tests with zero high or critical Trivy findings.

