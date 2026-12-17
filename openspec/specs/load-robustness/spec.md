# load-robustness — specification

## Purpose
Budgets and behavior of an instance under load, restart and long operations. Terms: a **no-op command** is a `git ls-remote` or a `git fetch` that receives nothing new. An **upstream operation** is one Git exchange between FacetEngine and the upstream repository (reference advertisement, then optionally a pack). "In front of GitHub" means the production setting; "in the suite" means `tests/e2e/run-load.sh`, whose upstream answers each HTTP request after 150 ms (calibrated so that the current code gives the production values). Each requirement is marked **[EXISTING]** (already promised by a canonical specification) or **[NEW]** (product decision to validate).

## Requirements

### Requirement: Declared V1 load envelope (issue #86)
The V1 performance guarantees apply inside a declared per-repository envelope of at most 2 GiB of packed Git data, 200,000 files, 200 identities, 500 grants, 100 simultaneous clients and 6 pushes per minute. The gateway MUST expose an alert and operator status when a repository or workload exceeds the envelope. It SHALL continue serving while resources are sufficient, but durations outside the envelope are best effort. If the instance lacks the disk or memory required for a repository, requests for that repository MUST receive the fixed capacity `503` response and other repositories MUST remain isolated and available.

#### Scenario: repository above the declared envelope
- **GIVEN** a repository exceeds one of the 2 GiB, 200,000-file, 200-identity, 500-grant or 6-pushes-per-minute thresholds while the instance still has resources
- **WHEN** a client reads or pushes
- **THEN** the operation remains available, the operator status and log carry an envelope alert, and no latency guarantee is claimed

#### Scenario: capacity shortage at the envelope boundary
- **GIVEN** the instance cannot reserve the disk or memory required by an authorized repository
- **WHEN** a member requests that repository
- **THEN** the gateway returns the fixed capacity `503` response without revealing repository details to unauthorized callers, and unrelated repositories continue to serve

### Requirement: No-op command cost
[NEW] A no-op command SHALL cause at most one upstream operation, and its p95 duration MUST stay under 2 s in front of GitHub (incremental fetch: p95 under 5 s).

#### Scenario: repeated no-op commands (A1)
- **GIVEN** u01 has an up-to-date clone and the upstream answers in 150 ms per request
- **WHEN** u01 runs `git ls-remote` three times and `git fetch` three times
- **THEN** each command causes at most one upstream operation, and the median duration is at most 1.0 s

### Requirement: Concurrent reads
[NEW] Concurrent reads by different identities SHALL be served in parallel: when the head has not changed, the upstream work MUST NOT grow with the number of clients, and no read MUST be refused because the head read or the rules loading waited behind other requests.

#### Scenario: 20 simultaneous no-op reads (B1)
- **GIVEN** 20 identities whose views are already computed, and a single read takes T
- **WHEN** the 20 identities run `git ls-remote` at the same time
- **THEN** all succeed within 3 x T + 0.5 s, with at most 2 upstream operations in total

#### Scenario: reads after a new head under load (I1)
- **GIVEN** a new head, an upstream answering in 300 ms per request and 60 simultaneous readers
- **WHEN** they run `git ls-remote`
- **THEN** no read is refused with `git-acl: access rules unavailable`

### Requirement: Push cost
[NEW] What the gateway reads from FacetEngine and the upstream for a push SHALL be bounded by the author's view and the pushed data, not by the size of the repository. A one-commit push MUST take less than 15 s at p95 in front of GitHub, and an instance MUST stay under 4 GiB of memory.

#### Scenario: small push on a big repository (C1)
- **GIVEN** a repository of 64 MiB (suite, small profile) or 1.2 GiB (large profile) and u01, whose view weighs V bytes
- **WHEN** u01 pushes one commit adding a 1 KiB file
- **THEN** the gateway reads at most 2 x V + 4 MiB from FacetEngine, the push takes at most 15 s, and the peak memory stays under 4 GiB

### Requirement: Push saturation
[NEW] When the instance processes as many pushes as allowed (`GITACL_MAX_CONCURRENT_PUSHES`), an additional push MUST be refused in less than 1 s with HTTP 503 and `Retry-After`, before any upstream read; `/ready` MUST answer in less than 1 s; reads MUST stay within their budget.

#### Scenario: push permit taken (D1)
- **GIVEN** one push permit, held by a push whose upstream write takes 30 s
- **WHEN** 8 other identities push 3 times each, a reader runs `git ls-remote` and `/ready` is probed every 0.5 s
- **THEN** each extra push gets 503 with `Retry-After` in less than 1 s, `/ready` answers 200 in less than 1 s, each read takes at most 3 s, and the holding push succeeds

### Requirement: Graceful shutdown
[NEW] On SIGTERM, the instance SHALL refuse new requests immediately (connection refused or 503) and complete the requests in flight, FacetEngine included, within 30 s, then exit with code 0.

#### Scenario: read in flight during a restart (G1)
- **GIVEN** a read in progress that needs about 12 s
- **WHEN** the container receives SIGTERM 2 s after its start
- **THEN** the read succeeds, a new request is refused, and the container exits with code 0

### Requirement: Push keepalive
[NEW] While a push is processed, the gateway SHALL send the client data (progress on the sideband channel or keepalive) at least every 10 s, so that hosts that close idle connections (Railway: 5 min) do not cut it.

#### Scenario: long push (H1)
- **GIVEN** an upstream that takes 25 s to answer the write
- **WHEN** u01 pushes
- **THEN** the client never waits more than 10 s without receiving data, and the push succeeds

### Requirement: Isolation under load
[EXISTING] (`vue-filtree`, "Visibility rule" and "Content of the view") What an identity receives SHALL stay limited to its view while other identities push and read concurrently.

#### Scenario: concurrent pushes and reads (J1)
- **GIVEN** 3 identities pushing in their folders and 7 identities fetching in a loop for 30 s
- **WHEN** each fetch, then a fresh clone by 13 identities, is inspected
- **THEN** no top-level folder outside the identity's view is present, and no marker or pushed token of another folder appears in any commit message or file of any commit.

### Requirement: Propagation
[NEW] (budget) An accepted commit SHALL be received by another reader of the folder on its next fetch, within 10 s of the end of the push in front of GitHub.

#### Scenario: reader of the same folder (K1)
- **GIVEN** u01 pushes a commit in a folder that u02 reads
- **WHEN** u02 fetches repeatedly
- **THEN** u02 receives the commit within 10 s

### Requirement: History length
[NEW] The cost of a no-op command and the number of upstream operations per command MUST NOT grow with the number of commits since putting into service.

#### Scenario: 600 new commits (L1)
- **GIVEN** the median duration B of a no-op command
- **WHEN** 600 commits are added upstream
- **THEN** the first read takes at most B + 5 s, the median afterwards is at most 1.25 x B + 0.2 s, and the number of upstream operations per command does not grow

### Requirement: Restart
[EXISTING] (`image-deployable`, "No durable state"; `controle-push`, "Push result read back from the upstream repository") After a restart, the instance SHALL become ready by itself, every accepted commit MUST be upstream, and a full clone MUST match the upstream.

#### Scenario: restart after pushes (M1)
- **GIVEN** three accepted pushes
- **WHEN** the container is restarted
- **THEN** `/ready` answers 200 within 120 s, the three commits are upstream, the repository admin's clone has the upstream head and tree, and u01's clone has its three files

### Requirement: Cold start
[EXISTING] (`image-deployable`, "Readiness check endpoint") with [NEW] budgets. A fresh instance SHALL answer `/ready` 200 by itself and serve a first full clone; the first clone of a ~22-folder view MUST take less than 2 min in front of GitHub.

#### Scenario: fresh instance (N1)
- **GIVEN** a new container, small (64 MiB) or large (1.2 GiB) repository
- **WHEN** it starts
- **THEN** `/ready` answers 200 within 60 s (small) or 600 s (large), the first clone of the `wide` view takes at most 30 s (small) or 120 s (large), and the repository admin's full clone matches the upstream tree

### Requirement: Native 500-facet load envelope

Load guarantees SHALL be measured against native `main.git` and `facets.git` repositories. The
benchmark MUST exercise K=1, 10, 100 and 500 impacted facets, bounded single-flight work, native
repack and recovery from deleted `facets.git`. There is no Josh process, upstream relay or 32-pack
ceiling in the measured production path. V1 MUST update all impacted facets before silently enabling
no lazy fan-out policy.

#### Scenario: fan-out under load
- **GIVEN** a deterministic write affects 500 facets
- **WHEN** the native benchmark runs
- **THEN** all impacted facets are accounted for, unaffected facets do no projection work and the
  measured result is compared with the launch SLO
