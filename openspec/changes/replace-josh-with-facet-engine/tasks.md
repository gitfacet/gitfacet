# Tasks

Each task names its implementation targets, OpenSpec contract and verification command.

## T0 — OpenSpec and contracts

- [x] **T0.1** Add ADR-020 and update `docs/adr/README.md`; create the proposal, design and all
  deltas. Contracts: `facet-engine` purpose and clean-break requirements. Verify with
  `npm run openspec:validate` when available and `git diff --check`.
- [x] **T0.2** Define public types and errors in `server/crates/core/src/facet_types.rs` and
  `server/crates/facet-engine/src/{lib,types}.rs`.
  Contracts: `facet-engine` storage, codec and budget requirements. Verify with
  `cargo test -p gitfacet-engine --lib`.

## T1 — Storage and native policy

- [ ] **T1.1** Implement `MainRepository` and `FacetRepository` in
  `server/crates/facet-engine/src/layout.rs` with `/cache/<tenant>/<repo>` validation and
  alternates. Contracts: `facet-engine` storage and isolation. Verify with
  `cargo test -p gitfacet-engine --test storage_tests`.
- [ ] **T1.2** Implement `NativePolicyStore` in `server/crates/facet-engine/src/policy_store.rs`.
  Contracts: `reference-repository`, `vue-filtree`. Verify with
  `cargo test -p gitfacet-engine --test policy_store_tests`.
- [ ] **T1.3** Implement `GF-FACET-PERIODS\0v1\0` encode/decode and hash validation in
  `server/crates/facet-engine/src/periods_codec.rs`. Contracts: `facet-engine` period codec. Verify with
  `cargo test -p gitfacet-engine --test storage_tests`.
- [ ] **T1.4** Implement ref transactions, metadata validation and crash recovery in
  `server/crates/facet-engine/src/refs.rs`. Contracts: `facet-engine` atomicity and recovery. Verify with
  `cargo test -p gitfacet-engine --test storage_tests` and a forced-crash fixture.

## T2 — Projection and freshness

- [ ] **T2.1** Implement `filter_tree` and memoization in `server/crates/facet-engine/src/tree.rs`. Contracts: `facet-engine`
  tree filtering and `vue-filtree` visibility. Verify with `cargo test -p gitfacet-engine --test projection_tests`.
- [ ] **T2.2** Implement deterministic commits, f2m/m2f and DAG merge projection in
  `server/crates/facet-engine/src/commit.rs` and `src/project.rs`. Contracts: `facet-engine` projection. Verify with
  `cargo test -p gitfacet-engine --test projection_tests`.
- [ ] **T2.3** Implement six event classes, semantic checkpoint reuse and V1 update-all fan-out in
  `server/crates/facet-engine/src/project.rs`, `src/fanout.rs` and `src/singleflight.rs`. Contracts: `facet-engine` fan-out. Verify with
  `cargo test -p gitfacet-engine --test projection_tests`.
- [ ] **T2.4** Implement Freshness Gate and pre-unlock revocation fence in `server/crates/facet-engine/src/freshness.rs`.
  Contracts: `facet-engine`, `vue-filtree`, `controle-push`. Verify with
  `cargo test -p gitfacet-engine --test projection_tests`.

## T3 — Property and benchmark suites

- [ ] **T3.1** Add `tests/oracle/josh/` and `server/crates/facet-engine/tests/three_way_property.rs` three-way property tests for incremental, rebuild and Josh
  oracle trees. Contracts: `facet-engine` oracle and `banc-e2e`. Verify with
  `JOSH_ORACLE=1 cargo test -p gitfacet-engine --test three_way_property`.
- [ ] **T3.2** Add deterministic 400–500 facet generator and Git-only K=1/10/100/500 benchmark in `tests/facet-engine/`.
  Contracts: `facet-engine`, `load-robustness`. Verify with
  `tests/facet-engine/run.sh --profile quick`.
- [ ] **T3.3** Add security attempts for full, abbreviated, ancestor, tree, gitlink and multi-want
  hidden OIDs. Contracts: `facet-engine` triple barrier. Verify with
  `tests/facet-engine/run.sh --profile month`.

## T4 — Gateway reads and pushes

- [ ] **T4.1** Refactor `server/crates/gateway/src/{lib,proxy,readiness}.rs` to
  `Gateway<T,I,P,F>` and namespaced local upload-pack. Contracts: `vue-filtree`,
  `reference-repository`. Verify with `cargo test -p gitacl-gateway`.
- [ ] **T4.2** Integrate `server/crates/gateway/src/push.rs` with latest-H, `cmd.old`, replay, CAS,
  read-back and pusher invariant. Contracts: `controle-push`. Verify with
  `cargo test -p gitacl-gateway --test push_native_tests`.
- [ ] **T4.3** Implement V1 impacted-facet priority and bounded background queue. Contracts:
  `facet-engine`, `load-robustness`. Verify with `tests/facet-engine/run.sh --mode gateway-http --profile quick`.

## T5 — Clean break, images and E2E

- [ ] **T5.1** Delete runtime `server/modules/{josh-pool,policy-josh,reference-repository}`, `mirror/`, Josh traits,
  leases and maintenance ceiling. Contracts: `pool-josh` retirement and `image-deployable`.
  Verify with `rg -n 'josh-proxy|JOSH_|josh-pool|32.pack' server dist infra`.
- [ ] **T5.2** Update `dist/Dockerfile*`, Railway configuration and scripts for Docker Alpine native
  image and persistent `/cache`. Contracts: `image-deployable`. Verify with
  `docker build -f dist/Dockerfile -t gitfacet-oss:native .` and `tests/ci/tasks.sh run dist-checks`.
- [ ] **T5.3** Wire hermetic native E2E and `run-facet-live-github.sh` against a real GitHub
  `identity-dev` repository. Contracts: `banc-e2e`. Verify with
  `tests/e2e/run-core.sh` and `tests/e2e/run-facet-live-github.sh`.
- [ ] **T5.4** Run security, recovery, repack and 500-facet Go/No-Go gates. Contracts: `load-robustness`
  and `facet-engine`. Verify with `tests/e2e/run-security.sh` and `tests/facet-engine/run.sh --mode gateway-http --profile month`.
- [ ] **T5.5** Record the Go/No-Go decision and measured 500-facet result in the canonical benchmark
  artifact. Contracts: `load-robustness`. Verify with `tests/facet-engine/run.sh --mode gateway-http --profile month`.
