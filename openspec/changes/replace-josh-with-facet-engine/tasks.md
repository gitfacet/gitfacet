# Tasks

Each task names its implementation targets, OpenSpec contract and verification command.

## T0 — OpenSpec and contracts

- [x] **T0.1** Add ADR-021 (`docs/adr/ADR-021-materialized-facets-engine.md`) and update `docs/adr/README.md`; create the proposal, design and all
  deltas. Contracts: `facet-engine` purpose and clean-break requirements. Verify with
  `npm run openspec:validate` when available and `git diff --check`.
- [x] **T0.2** Define public types and errors in `server/crates/core/src/facet_types.rs` and
  `server/crates/facet-engine/src/{lib,types}.rs`.
  Contracts: `facet-engine` storage, codec and budget requirements. Verify with
  `cargo test -p gitfacet-engine --lib`.

## T1 — Storage and native policy

- [x] **T1.1** Implement `MainRepository` and `FacetRepository` in
  `server/crates/facet-engine/src/layout.rs` with `/cache/<tenant>/<repo>` validation and
  alternates. Contracts: `facet-engine` storage and isolation. Verify with
  `cargo test -p gitfacet-engine --test storage_tests`.
- [x] **T1.2** Implement `NativePolicyStore` in `server/crates/facet-engine/src/policy_store.rs`.
  Contracts: `reference-repository`, `vue-filtree`. Verify with
  `cargo test -p gitfacet-engine --test policy_store_tests`.
- [x] **T1.3** Implement `GF-FACET-PERIODS\0v1\0` encode/decode and hash validation in
  `server/crates/facet-engine/src/periods_codec.rs`. Contracts: `facet-engine` period codec. Verify with
  `cargo test -p gitfacet-engine --test storage_tests`.
- [x] **T1.4** Implement ref transactions, metadata validation and crash recovery in
  `server/crates/facet-engine/src/refs.rs`. Contracts: `facet-engine` atomicity and recovery. Verify with
  `cargo test -p gitfacet-engine --test storage_tests` and a forced-crash fixture.

## T2 — Projection and freshness

- [x] **T2.1** Implement `filter_tree` and memoization in `server/crates/facet-engine/src/tree.rs`. Contracts: `facet-engine`
  tree filtering and `vue-filtree` visibility. Verify with `cargo test -p gitfacet-engine --test projection_tests`.
- [x] **T2.2** Implement deterministic commits, f2m/m2f and DAG merge projection in
  `server/crates/facet-engine/src/commit.rs` and `src/project.rs`. Contracts: `facet-engine` projection. Verify with
  `cargo test -p gitfacet-engine --test projection_tests`.
- [x] **T2.3** Implement six event classes, semantic checkpoint reuse and V1 update-all fan-out in
  `server/crates/facet-engine/src/project.rs`, `src/fanout.rs` and `src/singleflight.rs`. Contracts: `facet-engine` fan-out. Verify with
  `cargo test -p gitfacet-engine --test projection_tests`.
- [x] **T2.4** Implement Freshness Gate and pre-unlock revocation fence in `server/crates/facet-engine/src/freshness.rs`.
  Contracts: `facet-engine`, `vue-filtree`, `controle-push`. Verify with
  `cargo test -p gitfacet-engine --test projection_tests`.

## T3 — Property and benchmark suites

- [x] **T3.1** Add `tests/oracle/josh/` and `server/crates/facet-engine/tests/three_way_property.rs` three-way property tests for incremental, rebuild and Josh
  oracle trees. Contracts: `facet-engine` oracle and `banc-e2e`. Verify with
  `JOSH_ORACLE=1 cargo test -p gitfacet-engine --test three_way_property`.
- [x] **T3.2** Add deterministic 400–500 facet generator and Git-only K=1/10/100/500 benchmark in `tests/facet-engine/`.
  Contracts: `facet-engine`, `load-robustness`. Verify with
  `tests/facet-engine/run.sh --profile quick`.
- [x] **T3.3** Add security attempts for full, abbreviated, ancestor, tree, gitlink and multi-want
  hidden OIDs. Contracts: `facet-engine` triple barrier. Verified in `tests/facet-engine/bench.py`
  (`635/635` live probes blocked across all 6 categories with `0` leaks on `quick` and `month`).

## T4 — Gateway reads and pushes

- [x] **T4.1** Refactor `server/crates/gateway/src/{lib,proxy,readiness}.rs` to
  `Gateway<T,I,P,F>` and namespaced local upload-pack. Contracts: `vue-filtree`,
  `reference-repository`. Verify with `cargo test -p gitacl-gateway`.
- [x] **T4.2** Integrate `server/crates/gateway/src/push.rs` with latest-H, `cmd.old`, replay, CAS,
  read-back and pusher invariant. Contracts: `controle-push`. Verify with
  `cargo test -p gitacl-gateway --test push_native_tests`.
- [x] **T4.3** Implement V1 impacted-facet priority and bounded background queue. Contracts:
  `facet-engine`, `load-robustness`. Verified via `tests/facet-engine/bench.py` (`--mode engine-cli`
  and `--mode gateway-http`, `--profile quick` & `--profile month`: `8/8` `K=1/10/100/500`
  `GRANT`/`REVOKE` pushes OK, `GO`).

## T5 — Clean break, images and E2E

- [x] **T5.1** Delete runtime `server/modules/{josh-pool,policy-josh,reference-repository}`, `mirror/`, Josh traits,
  leases and maintenance ceiling. Contracts: `pool-josh` retirement and `image-deployable`.
  Verify with `rg -n 'josh-proxy|JOSH_|josh-pool|32.pack' server dist infra`.
- [x] **T5.2** Update `dist/Dockerfile*`, Railway configuration and scripts for Docker Alpine native
  image and persistent `/cache`. Contracts: `image-deployable`. Verify with
  `docker build -f dist/Dockerfile -t gitfacet-oss:native .` and `tests/ci/tasks.sh run dist-checks`.
- [x] **T5.3** Wire hermetic native E2E and `run-facet-live-github.sh` against a real GitHub
  `identity-dev` repository. Contracts: `banc-e2e`. Verified on final Rust commit `7553f0b`
  (`origin/main` merged) with `cargo test --workspace` (348 passed, 0 failed), Gate 2
  (`verify-dist-and-workflows.sh` 60 tests OK, `verify-public-export.sh` OK with Trivy 0 findings),
  all 5 hermetic local-Git E2E suites (`run-core.sh` 99/99 / 933 checks, `run-oidc-e2e.sh` 6/6,
  `run-security.sh` 76/76 / 384 checks, `run-load.sh` small 23/23, `run-endurance.sh` 45/45), and
  live hosted GitHub E2E `tests/e2e/run-facet-live-github.sh` (`15/15` `G1a`–`G6` against
  `gitfacet/git-acl-cd-e2e`).
- [x] **T5.4** Run security, recovery, repack and 500-facet Go/No-Go gates. Contracts: `load-robustness`
  and `facet-engine`. Verified via `tests/e2e/run-security.sh` (`76/76 PASS`),
  `tests/e2e/run-load.sh`, `tests/e2e/run-endurance.sh`, `JOSH_ORACLE=1` `three_way_property`
  (`2/2 PASS`), Gate 2 (`verify-dist-and-workflows.sh`, `verify-public-export.sh` OK), and
  `month` 500-facet benchmark (`GO`).
- [x] **T5.5** Record the Go/No-Go decision and measured 500-facet result in the canonical benchmark
  artifact. Contracts: `load-robustness`. Recorded in
  `docs/design/materialized-facets/benchmark-500-facets-month.md` (with raw JSON outputs
  `benchmark-500-facets-month.json` and `benchmark-500-facets-month-engine.json`).
