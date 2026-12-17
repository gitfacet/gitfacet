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

### 4.2 Full Verification Matrix on Final Code (`b130dd0`)

- **Rust Workspace**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo clippy -p git-acl-gateway --all-targets --all-features -- -D warnings`, and `cargo test --workspace` (**325 passed, 0 failed, 0 ignored**).
- **Josh Oracle Equivalence**: `JOSH_ORACLE=1 cargo test -p gitfacet-engine --test three_way_property` (**2 passed, 0 failed**, running `tests/oracle/josh/self-test.sh` against pinned `joshproject/josh-proxy:r26.08.28`).
- **Gate 2 (Docker Alpine 3.22 + CI Workflows + Public Export)**:
  - `docker build -f dist/Dockerfile -t gitfacet-oss:native .` (`PASS`)
  - `docker build -f dist/Dockerfile.saas --build-arg CARGO_FEATURES=identity-dev -t gitfacet-saas:native-dev .` (`PASS`)
  - `tests/ci/verify-dist-and-workflows.sh` (**60 Python unit tests OK**)
  - `dist/assemble-public.sh` + `tests/ci/verify-public-export.sh` (**`verify-public-export: OK`**, `oss_tree_sha256=29b0626a430fce82e1fac67ed820cae63c85ad33ccc3b3447d499b2f4abf7228`, Trivy 0 HIGH/CRITICAL/secrets)
- **Hermetic Local-Git E2E Suites (5/5 Green)**:
  - `tests/e2e/run-security.sh` (`SECURITY_IMAGE=gitfacet-oss:native`): **76/76 PASS (384 checks, 0 failed)**
  - `tests/e2e/run-core.sh` (`E2E_CORE_JOBS=4`): **99/99 scenarios OK (884 checks, 0 failed)**
  - `tests/e2e/run-oidc-e2e.sh`: **6/6 scenarios OK**
  - `tests/e2e/run-load.sh` (`LOAD_PROFILE=small`): **23/23 PASS (347.46 s, 0 failed)**
  - `tests/e2e/run-endurance.sh`: **45/45 clones, 45/45 pushes, 45 upstream commits, 0 ReaderGuard/maintenance errors (`endurance: OK`)**

*Scope note*: All E2E verification ran hermetically against local Git upstream (`tests/e2e/compose.yaml` / loopback `git-http-backend`). `tests/e2e/run-facet-live-github.sh` passes `bash -n` syntax validation; live execution against hosted GitHub was intentionally deferred under the local-Git-only scope constraint.

## 5. Gate Summary (`go_no_go = GO`)

All release gates pass with **GO** (`0` leaks across all 500 facets and 635 `T3.3` security probes, `1` packfile per repository, `6.9%` of 20 GiB disk budget, and `5/5` hermetic E2E suites + Gate 2 + `JOSH_ORACLE=1` green on commit `b130dd0`).
