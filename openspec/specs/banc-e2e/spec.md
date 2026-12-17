# banc-e2e — specification

> **Canonical specification** (source of truth). New capability, written on December 9, 2026 from [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md) (catalog of the 72 scenarios of the `core` module) and [`tests/e2e/README.md`](../../../tests/e2e/README.md) (existing suite). Decisions: [ADR-004](../../../docs/adr/ADR-004-packaging-docker-railway.md) (separation of test suite / Railway) and [ADR-005](../../../docs/adr/ADR-005-authentification-duale.md) (`dev` provider). Status: the existing suite (`tests/e2e/scenarios/`, scenarios 01 to 20) covers reading and the global push refusal; the 72 scenarios of the catalog are to be wired up, push included.

## Purpose

Check the complete gateway as a black box, with real `git` clients, without any external dependency: no real identity provider, no GitHub, no network. The suite is the proof that an identity only sees and modifies what its permissions allow, without leaks.

Terms: the **suite** is the set of containers launched by `tests/e2e/run.sh`. **Hermetic** means that everything it needs runs in its own containers, destroyed at the end. The **upstream** is the complete Git repository that the gateway protects; in the suite, it is a local Git server in a container. The **double oracle** is the fact of checking each scenario on both sides, on the client and in the upstream. **Railway** is the host of the real deployment.

## Requirements

### Requirement: Hermetic suite
The suite SHALL run, in an isolated Docker project: a local upstream repository (Git server in a container, service account), hardened FacetEngine, and the gateway built from `server/`. Only the gateway MUST be reachable from the workstation, on `127.0.0.1`. The suite MUST NOT depend on an external service (identity provider, GitHub, private registry) to run, apart from downloading the pinned base images. Everything it starts MUST be destroyed at the end.

#### Scenario: suite without external network
- **GIVEN** a workstation with Docker and the base images already present, without access to GitHub or to the identity provider
- **WHEN** `tests/e2e/run.sh` is launched
- **THEN** the scenarios run and their result does not depend on these services

### Requirement: Suite identity through the dev provider
The scenarios of the `core` module SHALL run with `IDENTITY_PROVIDER=dev`: each request carries `Authorization: Basic <user>:<user>`, and the identity is the user name (`identite` capability). OIDC token verification MUST be tested separately, in front of a mock identity provider (`tests/idp/`), so that the `core` suite stays independent of any OIDC configuration.

#### Scenario: identity chosen by the scenario
- **WHEN** a scenario runs `git clone http://bob:bob@127.0.0.1:<port>/private/depot.git`
- **THEN** the gateway processes the request with the identity `bob`

### Requirement: Separation of the suite and the Railway deployment
The suite and the Railway deployment SHALL use the same gateway code, but never the same configuration: the suite runs in `dev` in front of a local upstream; Railway runs in `oidc` in front of the real GitHub repository, with the private image built from `dist/Dockerfile` (`image-deployable` capability). No `OIDC_*` variable, no GitHub token and no Railway secret MUST NOT appear in `tests/`.

#### Scenario: no real secret in the suite
- **WHEN** one searches `tests/` for a GitHub token, an OAuth client secret or a Railway variable
- **THEN** none is found

### Requirement: Reference data set
The catalog scenarios SHALL start from the same initial repository, described in `tests/e2e/SCENARIOS.md` §2 (repository admins `antoine` and `etienne`, groups `@dev`, `@rh`, `@rh-directors`, `@managers`, built-in `@all`; tree `/`, `company-brain/`, `dev/`, `dev/archives/`, `rh/`, `rh/direction/`, `rh/archives/confidentiel/`, `users/alice/`, `users/bob/`, `juridique/`; variant without `@all` at the root for L03, L08 and A05), in the format described by the `format-permissions` capability (folder granularity, no agent). The upstream SHALL be reset to this state between two scenarios that write.

#### Scenario: reset between two write scenarios
- **GIVEN** scenario A04 has just added a file in `dev/`
- **WHEN** scenario A05 starts
- **THEN** the upstream is back to the initial state of the data set

### Requirement: Double oracle
Each scenario SHALL check the result on both sides. Client side: `git` exit code; on refusal, the HTTP code (401, 403, 404, 503) or the line `remote: git-acl: refusé : <path> : <code> : <explanation>`; after a clone or a fetch, the exact list of files, and the absence of any forbidden object, name or content in `git rev-list --all --objects` and `git log --all`; after an accepted push, no divergence on the next fetch. Upstream side: on refusal, head strictly unchanged and no branch created; on acceptance, head advanced by the expected commits only, only the `main` branch, linear history; in all cases, tree identifiers (`git rev-parse main:<folder>`) of hidden or unaffected folders strictly unchanged.

#### Scenario: refusal without leak
- **GIVEN** bob has no right on `rh/`
- **WHEN** bob pushes a file into `rh/`
- **THEN** the client sees a refusal with code `non-autorise` that only quotes the pushed path, and the upstream head has not moved

### Requirement: Catalog of the 72 scenarios
The suite SHALL cover the catalog of `tests/e2e/SCENARIOS.md` §3, from the simplest to the most complex: reading and visibility (L01–L14), addition (A01–A16), deletion (S01–S11), modification (M01–M14), collisions and hidden paths (C01–C12), moves, Git protocol and permission dynamics (X01–X16). Each scenario SHALL carry a tracking status (to do, partially covered, covered) and MUST be linked to the requirement it checks in the canonical specifications.

#### Scenario: tracking of a scenario
- **WHEN** one opens the S07 entry of the catalog
- **THEN** it indicates its status and the checked requirement (deletion of a visible folder that contains a hidden subfolder, `controle-push` capability)

### Requirement: Result classes and exit code
Each check SHALL be classified **DOIT TENIR** (MUST HOLD: a promise of the specification; a failure makes the suite fail), **OBSERVATION** (observed behavior, recorded with its value) or **ÉCART SPEC** (SPEC GAP: known difference with the specification, recorded as is, never hidden, without making the suite fail). The suite MUST exit with 0 if everything that must hold holds, 1 otherwise, 3 if the environment does not start.

#### Scenario: known gap
- **GIVEN** the push is not built yet and answers 403
- **WHEN** the suite runs an addition scenario accepted by the specification
- **THEN** the result is recorded as ÉCART SPEC as long as the feature is not delivered, then as DOIT TENIR once delivered

### Requirement: Running in continuous integration
The suite SHALL be run in continuous integration (GitHub Actions, `.github/workflows/`) on every pull request that touches `server/` or `tests/`, without secrets. Two suites MUST be able to run at the same time on the same machine (`GITACL_E2E_PROJECT=<name>`).

#### Scenario: pull request that breaks a rule
- **GIVEN** a modification of `server/` that serves a hidden file to `bob`
- **WHEN** continuous integration runs the suite
- **THEN** the suite exits with 1 and the pull request is marked as failed

### Requirement: Native FacetEngine Git gates

The hermetic suite SHALL run the native gateway and `tests/facet-engine/` through Git only. It MUST
include the three-way incremental/rebuild/oracle property gate, hidden-object barrier attempts,
repack and deleted-`facets.git` recovery. A native `run-facet-live-github.sh` gate SHALL exercise a
real GitHub `identity-dev` repository separately. Josh MAY run only in the oracle comparison process,
never in the client protocol path.

#### Scenario: 500-facet gate
- **WHEN** the deterministic 400–500 person benchmark runs at K=1, 10, 100 and 500
- **THEN** the suite records p50/p95/p99, RSS, disk, queue depth and the Go/No-Go result
