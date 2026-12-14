## ADDED Requirements

Terms: a "workspace" is the SaaS billing unit, which groups the repositories of a Clerk organization; its identifier is given by the `web` control plane. The "josh pool" is the set of josh-proxy processes that the SaaS gateway launches itself, one per active workspace. A "lease" is the authorization, held during a Git operation, to use the josh-proxy of a workspace.

### Requirement: One josh-proxy per active workspace
The SaaS gateway MUST itself launch one josh-proxy per active workspace, on the first lease only, with its own folder `<JOSH_POOL_CACHE_DIR>/<identifier>` (mode 0700). Two simultaneous leases for the same workspace SHALL cause only one launch. A workspace identifier not matching `^[a-z0-9][a-z0-9-]{0,63}$` MUST be refused without launching anything.

#### Scenario: first lease
- **GIVEN** no josh-proxy is running
- **WHEN** alice clones the repository of workspace A
- **THEN** a single josh-proxy starts, with A's folder, and the clone succeeds

#### Scenario: booby-trapped paths (M04)
- **WHEN** alice requests paths containing `@`, `:`, `~`, `%2e%2e`, `..` or three segments
- **THEN** each answer is 404, the control plane receives no call and no josh-proxy starts

### Requirement: Hardened launch
Each josh-proxy MUST be launched with `<JOSH_PROXY_BIN> --local <folder> --remote <JOSH_REMOTE> --port <port> --gc --require-auth`, in its own process group, with an environment cleared then rebuilt: `PATH`, `HOME`, `RUST_LOG`, and the Git settings `uploadpack.allowAnySHA1InWant`, `uploadpack.allowReachableSHA1InWant`, `uploadpack.allowTipSHA1InWant` set to `false`, `http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`. No secret variable MUST NOT be passed to it. The hardening SHALL be checked by the gateway on the first use of each process.

#### Scenario: environment of a josh-proxy
- **GIVEN** the gateway has received `INTERNAL_API_SECRET` and OIDC variables
- **WHEN** it launches a josh-proxy
- **THEN** the process environment only contains `PATH`, `HOME`, `RUST_LOG` and the `GIT_CONFIG_*` settings, and no secret

### Requirement: Rotating ports
Each launch MUST take the next free port of the range of 64 ports starting at `JOSH_POOL_BASE_PORT`, in rotation, and never the port of a josh-proxy known to the pool. A port is free if nobody listens on it and if listening without address reuse is possible there (the port of a stopped josh stays taken for about a minute). If no port of the range is free, the gateway MUST write an `ALERTE` and set the slot aside for 60 s.

#### Scenario: immediate takeover of a slot
- **GIVEN** `JOSH_POOL_MAX_WORKERS=1` and A's josh-proxy has just served a clone
- **WHEN** bob clones B, then alice clones A
- **THEN** the three clones succeed, each on a port different from the previous one

### Requirement: Maximum number of processes
At most `JOSH_POOL_MAX_WORKERS` josh-proxy MUST run at the same time (1 to 64, default 1, 4 in the SaaS image). Without a free slot, the gateway SHALL stop the least recently used josh-proxy without an ongoing lease and take its slot. If all have a lease, it SHALL wait for one to be released for `JOSH_POOL_ACQUIRE_TIMEOUT_SECS` (default 20), then answer 503 with `Retry-After: 5`.

#### Scenario: a single slot (M08)
- **GIVEN** `JOSH_POOL_MAX_WORKERS=1`
- **WHEN** operations are chained on A, then B, then A
- **THEN** all three succeed and never more than one josh-proxy runs

### Requirement: Stop on inactivity
A josh-proxy without a lease for `JOSH_POOL_IDLE_SECS` (default 600) MUST be stopped: stop signal to its group, then forced stop after `JOSH_POOL_STOP_GRACE_SECS`. A josh-proxy that has a lease MUST NOT be stopped. Its folder SHALL stay on disk, and its child processes SHALL be reaped (no zombie process).

#### Scenario: inactivity (M07)
- **GIVEN** `JOSH_POOL_IDLE_SECS=3`
- **WHEN** alice clones A, then 6 s pass, then she clones A again
- **THEN** no josh-proxy or zombie process remains after the wait, A's folder still exists and the second clone succeeds

### Requirement: Disk cleanup
Every 60 s, the gateway MUST measure the usage of the volume that holds `JOSH_POOL_CACHE_DIR`. Above `JOSH_POOL_DISK_HIGH_PCT` (default 80), it SHALL delete workspace folders from the least recently used to the most recent (date of `.gitfacet-last-used`), skipping those that have a lease, until it goes back below `JOSH_POOL_DISK_LOW_PCT` (default 60). Each folder is first renamed to `.trash-<id>-<timestamp>` under exclusivity, then deleted in the background. Above `JOSH_POOL_DISK_CRITICAL_PCT` (default 95), any request for a workspace without a folder MUST receive 503 and an `ALERTE` SHALL be written. At startup, the `.trash-*` folders MUST be deleted.

#### Scenario: disk at the critical threshold
- **GIVEN** the volume is 96% full and workspace C has no folder
- **WHEN** a person from C clones
- **THEN** the answer is 503, an `ALERTE` line is written, and the workspaces that already have a folder stay served

### Requirement: Pack maintenance per workspace
Each lease MUST go through `PackMaintenance` for its workspace: repacking one workspace SHALL neither block nor touch any other workspace.

#### Scenario: isolated repack (M09)
- **GIVEN** `JOSH_POOL_MAX_WORKERS=2` and `GITACL_REPACK_SOFT_PACKS=6`
- **WHEN** alice fills A up to the threshold while bob clones B in a loop
- **THEN** a repack is logged for A only, the number of packs of A goes down, no operation on B fails or waits, and B's pack files are not touched

### Requirement: Pool availability
The pool SHALL be ready if its root folder is writable, if `JOSH_PROXY_BIN` is executable and if disk usage is below the critical threshold. No josh-proxy needs to be running for `/ready` to answer 200.

#### Scenario: absent binary
- **GIVEN** `JOSH_PROXY_BIN` designates an absent file
- **WHEN** `/ready` is called
- **THEN** the answer is 503
