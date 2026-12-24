# FacetEngine: native Git materialized facets

> **Design overview:** [./materialized-facets.html](./materialized-facets.html)
>
> **Status:** implementation specification for the clean-break V1. This document describes the
> target implementation in `gitfacet/gitfacet`, while citing the current `origin/main` code that
> the migration replaces. Line references are repository-relative and refer to the checkout used
> for this review.

## 1. Context, objectives, and non-objectives

### 1.1 Problem and decision

GitFacet currently computes a caller-specific Josh projection during reads. `server/crates/gateway/src/proxy.rs` resolves
branches, rules, identity views, and pinned Josh advertisements on every clone/fetch, then checks
each upload `want` against an announcement retained in memory
(`server/crates/gateway/src/proxy.rs:42-60`, `server/crates/gateway/src/proxy.rs:1996-2051`,
`server/crates/gateway/src/proxy.rs:2314-2424`). `server/crates/gateway/src/push.rs` already owns admission, validation,
replay, conditional upstream writing, and read-back (`server/crates/gateway/src/push.rs:717-768`,
`server/crates/gateway/src/push.rs:1060-1152`, `server/crates/gateway/src/push.rs:1201-1365`).

The target is a clean break before launch. `FacetEngine` is a Rust implementation using `gix` and
plain Git object/ref semantics. Josh remains only as a test oracle. There is no production user or
SHA migration requirement. Existing clients re-clone after cut-over because facet commit IDs are
new deterministic IDs.

### 1.2 Scale envelope

The first production envelope is 200–500 active facets, each used for roughly 20 pulls and pushes
per day, over 200,000–2,000,000 upstream commits per year. A facet is a read-only projection of one
repository's `main` history under one compiled period list. The mental model is deliberately small.

* `main.git` is authoritative locally for fetched upstream objects and branch heads.
* `facets.git` contains only filtered commits and trees, with blobs borrowed from `main.git`.
* A facet namespace contains every branch for one `filter_hash`.
* Every facet ref has an upstream watermark and canonical periods metadata.
* The gateway serves only the caller's namespace after a freshness decision.
* A write is checked against the exact upstream head `H`, replayed onto `H`, CAS-written to
  GitHub, and then reflected in the pusher's facet.

### 1.3 Objectives

1. Make every read a normal Git Smart HTTP operation against a prebuilt namespace.
2. Preserve the ACL semantics in `server/crates/acl`, including period cutoffs, exact rename
   masking, `files:` cells, hidden-path refusal, and same-reader commit checks.
3. Preserve the current push safety contract and make the `cmd.old`/previous-commit check explicit.
4. Make revocation fail closed before any facet object can be served.
5. Make incremental projection and a from-scratch rebuild produce identical Git object IDs.
6. Keep all persistent repository state in native Git repositories on local persistent block storage.
7. Permit deletion and reconstruction of `facets.git` without correctness loss.
8. Provide an objective benchmark and Josh-oracle exit gate before removing runtime Josh.

### 1.4 Non-objectives

* No compatibility with old Josh-derived client SHAs.
* No direct client writes to a facet namespace.
* No SQLite, Postgres, sled, or metadata database in the engine.
* No S3/FUSE filesystem in the active read/write path.
* No NFS multi-writer repository.
* No Git protocol v2 requirement in V1. Existing v0 pkt-line handling may remain for compatibility,
  while native upload-pack is executed locally.
* No authorization decision based on a stale facet's stored filter hash alone.
* No merge commits accepted from a client push. Upstream GitHub merges are projected as DAG events.

### 1.5 V1 versus V2 fan-out policy

V1 updates **all impacted facets at write time**. A single path diff is computed once, then the
in-memory reverse directory selects impacted `filter_hash` values. Every selected facet is updated,
with bounded background parallelism when the fan-out is large. A facet for which no changed path is
visible performs zero Git projection work.

`FACET_PROACTIVE_MAX_K` and lazy fan-out for a common path affecting more than 30 facets remain a
V2 operational lever. The architecture already supports it through the freshness gate and
`project_facet(checkpoint)`. V1 benchmarks must measure K = 1, 10, 100, and 500 before enabling any
lazy policy.

## 2. Integration with the current gitfacet/gitfacet architecture

### 2.1 Current module map and migration disposition

| Current component | Current responsibility and anchors | V1 disposition |
|---|---|---|
| `server/crates/gateway/src/proxy.rs` | Route parsing, identity and tenant pipeline, branch snapshots, Josh advertisement cache, upload validation and relay (`server/crates/gateway/src/proxy.rs:219-235`, `server/crates/gateway/src/proxy.rs:1996-2051`, `server/crates/gateway/src/proxy.rs:2250-2488`) | Refactor to native `FacetGateway`. Keep route, auth, limits, no-store, branch and readiness behavior. Replace Josh URLs and relay with local upload-pack. |
| `server/crates/gateway/src/push.rs` | Admission, body/pack parsing, per-repository queue, rules-at-H checks, `cmd.old`, ancestry, `acl::push_policy`, replay, lease, read-back (`server/crates/gateway/src/push.rs:305-567`, `server/crates/gateway/src/push.rs:717-1152`, `server/crates/gateway/src/push.rs:1201-1365`) | Preserve the safety sequence. Replace `Work::replay_on` and `view_check` integration with `FacetEngine` replay/projection and the pusher-tip invariant. |
| `server/crates/gateway/src/readiness.rs` | Bounded background refresh and `/ready` decisions (`server/crates/gateway/src/proxy.rs:1509-1603`) | Preserve bounded readiness. Add main/facet health and engine queue state. |
| `server/crates/acl` | Pure ACL model, filter compilation and period history. `compile::check`, `Acl::compile` (`server/crates/acl/src/compile.rs:13-17`, `server/crates/acl/src/compile.rs:44-55`, `server/crates/acl/src/compile.rs:195-241`), `RightsHistory::view` (`server/crates/acl/src/periods.rs:34-83`, `server/crates/acl/src/periods.rs:207-347`) and push policy (`server/crates/acl/src/push_policy.rs:1-15`, `server/crates/acl/src/push_policy.rs:483-759`) | Keep intact. Add a serialization adapter for `FacetPeriods`; never weaken existing path checks. Josh filter rendering is retained as the oracle input and compatibility representation. |
| `server/crates/core/src/acl_store.rs` | Rules/view caches, rights history, first-parent chain and moves (`server/crates/core/src/acl_store.rs:243-327`, `server/crates/core/src/acl_store.rs:474-535`, `server/crates/core/src/acl_store.rs:537-672`) | Keep ACL semantics. Replace `PolicyStore` calls that read Josh with `NativePolicyStore` backed by `main.git`. Preserve bounded caches and fail-closed `RulesError`/`ViewError`. |
| `server/modules/reference-repository/src/lib.rs` | Per-tenant bare reference repository, upstream checks, fetch, branch snapshots, path/rules/rename history (`server/modules/reference-repository/src/lib.rs:210-230`, `server/modules/reference-repository/src/lib.rs:780-839`, `server/modules/reference-repository/src/lib.rs:940-1040`, `server/modules/reference-repository/src/lib.rs:1406-1647`) | Refactor to `MainRepository` for `main.git`, retaining `ReferenceGitService` only if an internal read-only compatibility service is useful during rollout. The authoritative object/ref code moves to `gix`. |
| `server/modules/policy-josh/src/lib.rs` | Josh GraphQL head/rules/history and local rules repository (`server/modules/policy-josh/src/lib.rs:33-52`, `server/modules/policy-josh/src/lib.rs:433-487`, `server/modules/policy-josh/src/lib.rs:621-776`) | Delete runtime URL compiler and Josh policy implementation. Port its local Git operations to `NativePolicyStore`. Josh parsing remains test-only. |
| `server/modules/josh-pool/src/lib.rs` | Process pool, leases, disk cleanup, hardening, worker lifecycle (`server/modules/josh-pool/src/lib.rs:1-18`, `server/modules/josh-pool/src/lib.rs:353-443`, `server/modules/josh-pool/src/lib.rs:1012-1113`) | Delete. No runtime Josh process, lease, URL, or 32-pack ceiling. |
| `server/crates/core/src/maintenance.rs` | Josh overlay repack thresholds 20/28 and hard limit `<32` (`server/crates/core/src/maintenance.rs:1-14`, `server/crates/core/src/maintenance.rs:30-32`, `server/crates/core/src/maintenance.rs:80-90`, `server/crates/core/src/maintenance.rs:250-318`) | Delete. Replace by native Git maintenance described in §3.6. |
| `server/crates/core/src/traits.rs` | `IdentityProvider`, `TenantResolver`, `JoshRuntime`, `PolicyStore` (`server/crates/core/src/traits.rs:17-68`) | Keep identity/tenant/upstream traits. Remove `JoshRuntime` from `Gateway`; add `FacetStore` and `FacetProjector` traits. Extend `PolicyStore` with native branch/rules methods or implement an adapter. |
| `server/crates/gateway/src/static_josh.rs` | Test/static Josh runtime | Move to `tests/oracle/josh` and compile only in oracle tests. |
| `dist/Dockerfile*`, `dist/railway/*`, `infra/` | Current image ships Josh and `/cache/josh`/`/cache/reference` (`dist/Dockerfile.saas:77-110`, `dist/release/Dockerfile:80-107`) | Ship one Rust gateway image with `gix` and `git-upload-pack`/`git-receive-pack` helpers. Mount `/cache` as persistent block volume. Remove Josh env vars and process health checks. |
| `web/` | Server-side GitHub contents/tree reads and MCP reader (`web/lib/github.ts:1-18`, `web/lib/github.ts:24-118`, `web/lib/server/reader.ts:17-90`, `web/lib/server/mcp.ts:1-44`) | Route repository content through an authenticated Facet API. Keep workspace/session ACL checks as outer authorization and add the native freshness gate before every content read. |
| `mirror/` duplicate | Duplicate object store in old deployment design | Delete. `main.git` is the sole full local repository. |

The current generic gateway assembly is `Gateway<T,I,P,J>` with `josh: J`
(`server/crates/gateway/src/lib.rs:36-48`). The target becomes `Gateway<T,I,P,F>` where `F: FacetStore`
and no runtime Josh generic exists. `IdentityProvider` and `TenantResolver` remain unchanged
(`server/crates/core/src/traits.rs:17-43`).

### 2.2 New crate and exact Rust boundaries

Create `server/crates/facet-engine/` with these modules.

```text
facet-engine/
  src/lib.rs          FacetEngine, FacetStore, configuration and errors
  src/types.rs        FacetKey, FacetPeriods, PeriodRule, Checkpoint, ProjectOutcome
  src/layout.rs       MainRepository, FacetRepository, refs and path validation
  src/tree.rs         filter_tree and tree/object memoization
  src/commit.rs       deterministic commit construction and metadata rules
  src/project.rs      project_facet, replay and DAG merge handling
  src/refs.rs         ref-transaction, fan-out metadata and recovery
  src/freshness.rs    freshness gate and rule validity comparison
  src/maintenance.rs  commit-graph, MIDX, repack, purge and metrics
  src/singleflight.rs OnceCell/single-flight build de-duplication
```

Core public contracts:

```rust
pub trait FacetStore: Send + Sync {
    async fn main_head(&self, repo: &RepoKey, branch: &str) -> Result<Oid, EngineError>;
    async fn sync_main(&self, repo: &RepoKey, expected_remote: Option<Oid>) -> Result<MainSync, EngineError>;
    async fn facet_ref(&self, key: &FacetKey, branch: &str) -> Result<Option<Oid>, EngineError>;
    async fn project_facet(&self, request: ProjectRequest) -> Result<ProjectOutcome, EngineError>;
    async fn freshness(&self, request: FreshnessRequest) -> Result<FreshnessDecision, EngineError>;
}
```

`NativePolicyStore` implements the existing `PolicyStore` methods using `main.git`. The existing
`AclStore<P>` continues to cache valid/invalid rules by `(RepoKey, head)` and views by
`(RepoKey, head, identity)` (`server/crates/core/src/acl_store.rs:243-259`, `server/crates/core/src/acl_store.rs:388-410`). It must
never cache a transient upstream error as a valid rule state, preserving `server/crates/core/src/acl_store.rs:490-499`.

### 2.3 Before and after flow

```text
CURRENT READ
client
  -> gateway route/auth/tenant
  -> Josh lease + hardening
  -> read upstream/reference head H
  -> rules_at(H), view_at(H)
  -> GET /info/refs on josh URL pinned at H and filter
  -> rewrite advertisement, remember (identity, H, tip)
  -> POST upload: validate exact announced want
  -> josh upload-pack filters objects on demand

TARGET READ
client
  -> gateway route/auth/tenant
  -> sync/check GitHub head and rules in main.git
  -> resolve person and FacetPeriods
  -> freshness gate for filter_hash and branch
  -> GIT_NAMESPACE=facets/<filter_hash> git-upload-pack on facets.git
  -> plain Smart HTTP stream; no Josh lease, URL, or filter relay

TARGET PUSH
client -> gateway receives complete pack
  -> admission and per-repository FIFO lock
  -> latest GitHub snapshot H and rules at H
  -> verify cmd.old == caller facet tip at H
  -> verify linear history, paths, permission files, readers
  -> deterministic replay onto full main tree H
  -> one --force-with-lease=refs/heads/<B>:<H>
  -> uncached read-back and exact upstream outcome
  -> atomically update main.git + pusher facet + metadata
  -> update every impacted facet in V1, bounded in background when needed
```

The current pipeline authenticates before tenant resolution and keeps unknown repositories
indistinguishable from unauthorized ones (`server/crates/core/src/traits.rs:28-42`,
`server/crates/gateway/src/proxy.rs:921-950`). The target keeps this ordering and adds the
freshness gate after identity resolution and before any facet ref is exposed.

## 3. Native Git storage and maintenance

### 3.1 Active storage medium and isolation

The active store is a persistent local block volume mounted at `/cache`, formatted ext4 or XFS.
Supported deployment examples are a Railway volume, a Hetzner NVMe volume, or AWS gp3. Production
must never use tmpfs, S3/FUSE, or NFS multi-writer for active Git repositories. One Writer owns a
repository's refs and projection queue. Reader nodes receive replicated Git repositories on their
own local NVMe and never write the same repository concurrently.

GitHub remains the source of truth for `main.git`. S3/R2 is optional disaster-recovery storage only.

### 3.2 Exact layout

```text
/cache/<tenant>/<repo>/
  main.git/
    HEAD
    refs/heads/<branch>
    objects/                         # every fetched upstream object, blobs once
    info/
    objects/info/commit-graph        # or objects/info/commit-graphs/commit-graph-chain
    objects/pack/multi-pack-index
  facets.git/
    HEAD                             # unused symbolic default, kept valid
    config                           # receive.denyCurrentBranch=ignore; uploadpack hardening
    objects/
      info/alternates                # ../main.git/objects
      info/commit-graph              # or objects/info/commit-graphs/commit-graph-chain
      pack/multi-pack-index
    refs/namespaces/facets/refs/namespaces/<filter_hash>/refs/heads/<branch>
    refs/facets-meta/<filter_hash>/upstream/<branch>
    refs/facets-meta/<filter_hash>/periods
    refs/facets-meta/<filter_hash>/f2m  # ref to the fan-out tree
    refs/facets-meta/<filter_hash>/m2f  # ref to the fan-out tree
```

No third directory or external database exists on disk. The reverse path index (`path_prefix -> Vec<filter_hash>`) and active identity-to-filter bindings are rebuilt in RAM on startup from `.org/` and `.permissions` in `main.git` (a few kilobytes for 500 facets) and updated in RAM whenever a commit touches rules or directory files.

`<tenant>` and `<repo>` are validated path components using the same rules as `RepoPath::parse`
(`server/crates/core/src/types.rs:36-79`) and `ReferenceRepository::with_http`
(`server/modules/reference-repository/src/lib.rs:702-731`). A repository must not escape its
tenant directory.

A client branch ref is exactly
`refs/namespaces/facets/refs/namespaces/<filter_hash>/refs/heads/<branch>`. The serving process sets
`GIT_NAMESPACE=facets/<filter_hash>` and opens only `facets.git`. In Git's namespace semantics
(`gitnamespaces(7)`, which expands `/` into `/refs/namespaces/`),
the process sees `refs/heads/<branch>` while the physical ref remains outside client control.

### 3.3 Metadata refs and binary formats

`filter_hash` is SHA-256 lower-case hex of the canonical UTF-8 serialization of all compiled
periods. The canonical serialization is length-prefixed and sorted by period start, so equivalent
rules produce one namespace:

```text
GF-FACET-PERIODS\0v1\0
<count:u32-be>
repeat count times:
  <start_main_oid:20 raw bytes>          # 20 zero bytes for the initial period from root
  <flags:u8>                             # bit 0 = history_no_splice
  <rule_id:32 raw SHA-256 bytes>
  <include_dirs_count:u32-be>  repeat: <len:u32-be><UTF-8 bytes>   # sorted canonically
  <include_files_count:u32-be> repeat: <len:u32-be><UTF-8 bytes>   # sorted canonically
  <exclude_paths_count:u32-be> repeat: <len:u32-be><UTF-8 bytes>   # sorted canonically
```

The exact bytes are written as one Git blob. `refs/facets-meta/<filter_hash>/periods` points to it.
A reader validates the header, count bounds, OID lengths, flags, sorted order of all three path
lists, and recomputes the hash before trusting it.

`refs/facets-meta/<filter_hash>/upstream/<branch>` points directly to the 20-byte commit OID in
`main.git` that was integrated into the facet branch. It is a ref to a commit object, never a text
watermark.

`f2m` and `m2f` are Git trees with Git-Notes-style fan-out. The refs
`refs/facets-meta/<filter_hash>/f2m` and `.../m2f` each point to the root tree. Each leaf is a blob
containing exactly 20 raw bytes. The leaf name is the remaining hexadecimal OID after a two-byte
hexadecimal fan-out. For `f2m`, key = facet commit OID and value = main commit OID. For `m2f`, key =
main commit OID and value = facet commit OID. A lookup descends from that root through
`<first-two>/<rest>` in `gix`, so expected lookup is O(1) in the number of entries.

The mapping is metadata outside the client namespace. Never write `<main_oid>` into a facet commit
message, author field, trailer, tree, or parent list. That would leak an upstream SHA and would
break the push invariant that the pusher's facet tip equals the SHA in `cmd.new`. The mapping belongs
only in the protected `m2f`/`f2m` metadata trees.

The in-memory reverse index is derived purely from `.org/` and `.permissions` in `main.git` on
startup and on each rules change; it is never persisted inside `facets.git`, never read by
`git-upload-pack`, and is not a source of authorization truth.

### 3.4 Atomic update transaction

A single logical projection update stages all new objects first, then performs one Git ref
transaction. The transaction updates, for every changed branch, all of:

1. `refs/namespaces/facets/refs/namespaces/<hash>/refs/heads/<branch>`
2. `refs/facets-meta/<hash>/upstream/<branch>`
3. `refs/facets-meta/<hash>/periods`
4. `refs/facets-meta/<hash>/f2m` root fan-out tree
5. `refs/facets-meta/<hash>/m2f` root fan-out tree

Use `gix::refs::transaction` or the equivalent `git update-ref --stdin` transaction with old OID
checks. Build metadata trees in a temporary object database, fsync loose/pack objects, fsync the
repository, then commit refs. The branch ref and `upstream` ref carry the same old watermark check.

Crash rules:

* Before ref commit, staged unreachable objects are harmless and later pruned.
* After ref commit, all objects referenced by the new heads and metadata are durable.
* A crash cannot expose a new branch with an old watermark or new watermark with an old branch.
* After a restart, check a namespace at its first use. If branch/upstream/periods/mapping validation
  fails, do not serve the facet and rebuild it from `main.git`. The process remembers the mapping
  roots it has checked, so later reads do not walk the mappings again.
* A stale old metadata tree is never served if its periods blob fails hash or schema validation.

Do not update a branch ref with `update-ref` separately from metadata. A ref transaction is the
correctness boundary.

### 3.5 Main repository synchronization

`MainRepository` keeps the current safeguards from `ReferenceRepository` while replacing subprocess
parsing with `gix` where practical. The current implementation checks all remote branches, validates
the default branch and max-branch ceiling (`server/modules/reference-repository/src/lib.rs:802-839`),
fetches missing objects under `fetch_lock`, prunes removed branches, and validates every expected
head before publishing the snapshot (`server/modules/reference-repository/src/lib.rs:940-1040`). The native implementation must preserve those
properties.

The latest remote branch snapshot is obtained from GitHub using `ls-refs` or `ls-remote`, with a
bounded timeout. Under the per-repository write lock, the engine fetches exactly the missing delta,
then verifies the remote OID is present in `main.git` before considering H current. A webhook is a
hint only. If a webhook says a push happened, the gateway still obtains a fresh remote OID and
fetches it. If the webhook is delayed or absent, the next freshness gate performs the same check.

### 3.6 Maintenance, GC, and capacity

The old maintenance module exists because Josh stops reading after 32 packs and enforces soft/hard
thresholds 20/28 (`server/crates/core/src/maintenance.rs:1-14`, `server/crates/core/src/maintenance.rs:80-90`). Those limits disappear.
Native maintenance is independent for `main.git` and `facets.git`:

```text
git commit-graph write --reachable --split --changed-paths
git pack-objects --incremental --non-empty          # one slice of the loose objects
git multi-pack-index write
git multi-pack-index repack --batch-size=<bytes>    # copies small packs into a larger one
git multi-pack-index expire                         # deletes the packs that were copied
```

`gix` reads commit-graph generation numbers and changed-path Bloom filters. If a graph or Bloom file
is absent, corrupt, or unsupported, the engine falls back to bounded object traversal. A fallback is
slower, never wider in visibility, and emits a metric.

The first rebuild of 500 facets over 200,000 commits writes about 850,000 loose objects. One command
over all of them would take tens of minutes, so no step grows with the store:

1. **Pack, without a lock.** Each command packs at most 10,000 loose objects. A command that times out
   loses its own slice only, and the next pass skips what the earlier slices packed.
2. **Merge, without a lock.** From 50 packs on, Git copies about 256 MiB of small packs into one new
   pack. Larger packs stay as they are.
3. **Delete the merged packs, without a lock.** The engine first waits for an instant without readers or
   projections, so that nobody still uses the index from before the merge. The current index points at
   the new pack only, so whoever arrives later never needs the old ones, even while it still names them.
4. **Delete the loose copies of packed objects, under the Writer lock.** This starts once no reader is
   active. It lets projections through every second, and it stops as soon as a reader arrives.

Loose files need the lock because `gix` looks them up twice, and reports a missing object when the file
disappears in between, even though a pack holds the object.

A Git process killed during step 3 can leave an index that names deleted packs. Reads still work, but Git
refuses to update such an index, so the next pass removes it before it writes a new one.

While readers stay active, for example during a rebuild, steps 1 and 2 continue and the store holds each
packed object twice. Never delete an object reachable from any main branch, facet branch, metadata ref,
or active staging repository.

Purge orphaned facets by comparing active person/filter records derived from `.org/` and
`.permissions` in `main.git` at the current heads with namespace and metadata refs in `facets.git`.
Remove only a namespace with no active binding, no in-flight request, and no retention lease.
Run separate disk gauges for `main.git`, `facets.git`, staged objects, and graph/pack overhead.

### 3.7 Concrete sizing and durability budget

Start lean on Railway with the existing **20 GiB persistent volume and 4–8 GiB RAM** (removing Josh's
duplicate `mirror/`, `sled`, and per-handle caches reduces launch disk use to ~3–4 GiB on a 1.3 GiB
repository) and calibrate scale-up strictly from the 500-facet synthetic benchmark measurements.

Projected scale-up tiers once real commit volume grows:

* **200,000 commits (~1 month at 10k/day, 200–500 facets):** expected use 10–20 GiB; budget
  **50–100 GiB NVMe and 8–16 GiB RAM**, keeping below 60% before repack because a safe repack can
  briefly require roughly 2x the packed working set.
* **2,000,000 commits (~1 year, 5% mean visibility):** budget **250 GiB NVMe and 16–32 GiB RAM**
  (**500 GiB** at 25% visibility).

These are capacity targets, not correctness assumptions.
The engine must expose actual counters and fail readiness before the volume reaches the configured
reserve.

Blobs are duplicated zero times through alternates. A visible commit's new commit/tree metadata is
approximately 500 bytes in the planning model. A metadata ref is approximately 41 bytes before
`packed-refs` overhead. Five hundred facet namespaces therefore typically use 40–80 KiB of packed
ref names, excluding object and tree fan-out overhead.

Hourly or daily snapshots of `main.git` and `facets.git` to S3/R2 are optional DR. They are not
mounted into the active path. A new Writer restores the latest snapshot locally, verifies Git
connectivity and metadata, then fetches the missing GitHub delta. The target recovery time is
10–40 seconds for repositories below 50k–200k commits, subject to volume throughput. Since
`facets.git` is reconstructible, a snapshot may omit it only when the recovery objective accepts a
full rebuild.

Scale-out is one Writer with local NVMe and K Reader nodes with independent local NVMe replicas.
Replication transfers `main.git` and `facets.git` using Git bundles or pack streaming plus an atomic
snapshot marker. Readers never accept pushes and never share a writable filesystem.

## 4. Projection engine: `project_facet`

### 4.1 Public types

The implementation must use explicit types rather than passing filter strings through the gateway.

```rust
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct FacetKey {
    pub repo: RepoKey,
    pub filter_hash: Sha256,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PeriodRule {
    pub rule_id: Sha256,
    pub start_main: Option<Oid>, // None for the initial period from root (20 zero bytes in blob)
    pub include_dirs: Vec<RepoPath>,
    pub include_files: Vec<RepoPath>,
    pub exclude_paths: Vec<RepoPath>,
    pub history_no_splice: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FacetPeriods {
    pub rules: Vec<PeriodRule>,
    pub canonical_blob: ObjectId,
    pub filter_hash: Sha256,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub last_upstream: Oid,
    pub facet_tip: Option<Oid>,
    pub periods_blob: ObjectId,
    pub periods_hash: Sha256,
}

pub struct ProjectRequest<'a> {
    pub key: FacetKey,
    pub branch: &'a str,
    pub target_head: Oid,
    pub periods: FacetPeriods,
    pub checkpoint: Option<Checkpoint>,
    pub mode: ProjectionMode,
}

pub enum ProjectionMode { Incremental, Rebuild }

pub struct ProjectOutcome {
    pub facet_tip: Option<Oid>,
    pub upstream_tip: Oid,
    pub changed: bool,
    pub rebuilt: bool,
    pub f2m: Vec<(Oid, Oid)>,
    pub m2f: Vec<(Oid, Oid)>,
}
```

`Oid` is a typed Git object ID. V1 is SHA-1 because the current repositories and GitHub protocol
use 40-character IDs (`server/crates/core/src/acl_store.rs:818-820`,
`server/crates/gateway/src/push.rs:75-112`). The engine must keep the object-format abstraction
so SHA-256 repositories can be introduced later without changing ref semantics.

### 4.2 Determining periods

The semantic source remains `Acl::compile` and `RightsHistory::view`. `compile::CellTree` models
folders and `files:` cells (`server/crates/acl/src/compile.rs:65-119`), rejects unsafe path
characters (`server/crates/acl/src/compile.rs:44-55`), handles closed folders and file exclusions (`server/crates/acl/src/compile.rs:133-190`), and renders the
simple filter (`server/crates/acl/src/compile.rs:219-241`). `RightsHistory::view` computes readability across all states,
period starts, retained moves, boundaries, masking, and `history="no-splice"`
(`server/crates/acl/src/periods.rs:164-205`, `server/crates/acl/src/periods.rs:257-347`).

`FacetPeriods` is the native equivalent of the resulting `View`, with each period expanded into
path predicates. The compiler must preserve these exact rules:

* A path is visible only when the caller can read it in the current state and every later valid
  state through the tip.
* Invalid intermediate states are readable only when both adjacent valid states allow the path,
  as implemented by `RightsHistory::readable` (`periods.rs:164-192`).
* A grant starts visibility at the granting commit. It never reveals earlier history.
* A revoke removes the path from earlier history and current history, requiring a rebuild.
* An exact move from P to Q is retained only when Q is not visible at the move and P was readable
  before it. P is masked before the move, following `periods.rs:257-285`.
* Closed folders stop inherited access. `files:` entries are individual cells.
* `.org/` and all `.permissions` files are included in the rules projection used to compute periods,
  but are not exposed unless the native ACL says the caller may read them.
* An unsafe path or a filter over 32 KiB remains a fail-closed error during compatibility parsing.
  The native engine may avoid a URL-size limit, but it must retain the path allowlist and expose a
  separate configured memory bound rather than silently widening a view.

### 4.3 Checkpoint reuse contract

Let `R_old` be the canonical period sequence stored by the checkpoint, `R_new` the requested
sequence, `L` the checkpoint's `last_upstream`, and `T` the target head. Incremental reuse is valid
exactly when:

```text
ancestor_main(L, T) = true
and L is a commit in main.git
and periods_blob(R_old) is valid and hashes to checkpoint.periods_hash
and rules_semantically_equal(R_old, R_new, interval [root, L]) = true
and no REVOKE or retained move has an effective boundary < L
and every parent/fork needed to reach T is available in main.git
```

`rules_semantically_equal` compares the effective path readers at every rights state reachable on
`[root, L]`, not the raw filter hash. This is required because a `GRANT` can change the current
filter while leaving the already-built history valid. A changed `filter_hash` therefore does not
alone force a rebuild.

Force a rebuild from the root (or the earliest safe root checkpoint) if any of these holds:

* `L` is not an ancestor of `T`.
* A `REVOKE` changes a reader set for any path that was visible in a period ending at or before L.
* `moves_at` places a retained source-path mask before L.
* A period blob is missing, malformed, has a different hash, or its rule identity cannot be
  reproduced from `main.git`.
* A merge fork point cannot be resolved to a known main commit and facet mapping.
* The target branch was force-updated or deleted and recreated.
* The old facet namespace was restored from an untrusted snapshot.

The implementation may retain a valid earlier checkpoint and replay from it, but the proof condition
must be evaluated for every skipped segment. It must never assume that `last_upstream` is fresh merely
because the ref exists.

### 4.4 `filter_tree`

`filter_tree(rule_id, tree_oid, path_prefix)` returns a filtered tree OID and uses a concurrent
memo table keyed by `(rule_id, tree_oid, path_prefix)`. The rule ID includes the effective period
and path-cell semantics. The algorithm uses `gix` tree decoding and object writing.

For each tree entry in deterministic byte-name order:

1. Reject or hide entries whose path is outside the rule's visible directory/file cells.
2. For a tree, recurse only when the directory is visible or contains a visible descendant.
3. For a blob, preserve the existing blob OID exactly. Never copy or rewrite blob bytes.
4. For a symlink, apply the ordinary path rule. A symlink is not followed.
5. For a gitlink/submodule (`0o160000`), preserve it only if the path is visible. The push policy
   still rejects newly pushed gitlinks (`server/crates/acl/src/push_policy.rs:586-590`).
6. Preserve executable mode bits for visible regular files.
7. Omit empty directories. Git trees do not represent empty directories, so a directory with no
   surviving entries returns `None`.
8. If the resulting ordered entries and modes equal the source tree, return the source tree OID.
   Otherwise write one deterministic tree object and memoize it.

No blob enters `facets.git` unless it is already reachable from `main.git` through the alternates
store. The engine must verify that every referenced blob exists in `main.git` before committing a
facet tree.

### 4.5 Commit rewriting

For each main commit C, obtain its tree and parents from `main.git`. Compute `tree_filt` under the
period active at C. The facet commit rules are:

* If `tree_filt` equals the filtered first-parent tree and no visible parent topology changed, emit
  no facet commit and advance the main watermark only.
* Otherwise create a commit with the filtered tree and the simplified facet parents.
* Preserve `author`, `committer`, author timestamp, committer timestamp, timezone offsets, message,
  and encoding exactly. Preserve no `gpgsig` header. Do not add main OIDs, filter hashes, or engine
  trailers to the commit.
* For a normal linear commit, the sole parent is the prior facet commit.
* A commit that changes only hidden content is omitted. Its main-to-facet mapping is intentionally
  absent or maps to the last facet commit according to the mapping policy. `m2f` must record the
  exact semantic result used by push fork resolution, never invent a commit object.
* The commit object is written with Git's canonical header ordering and exact raw bytes so rebuilds
  produce identical OIDs.

The pusher invariant follows from this rule. If the gateway replays a pushed commit with the same
metadata and its visible tree is unchanged by the ACL state at H, the facet tip is exactly the
client's `cmd.new`, or its copy with the author and committer replaced by the pusher's recorded
identity (Q-67). If rights self-modify the pusher's view, the upstream write remains accepted but
`new_facet_tip != cmd.new` is reported as `VIEW_DIFFERS` and the pusher is required to fetch a new
history.

### 4.6 DAG and GitHub merge handling

Upstream GitHub can contain merge commits even though client pushes are linear. The engine must
project the full DAG deterministically.

For a merge C with parents P1, P2, ...:

1. Project each parent independently using `m2f`. A missing mapping triggers a bounded rebuild of
   the parent lineage, never a guessed parent.
2. Filter C's tree under C's effective period.
3. Remove null parents, duplicate facet parents, and parents that are ancestors of an earlier parent,
   keeping the original parent order for remaining non-redundant parents.
4. If all simplified parents are absent, C is a root facet commit only when the filtered tree is
   non-empty and the main commit is a true root. Otherwise omit the empty commit.
5. If the filtered tree equals the tree implied by the simplified first parent and no second-parent
   content survives, omit C. Otherwise write a merge commit preserving C's author, committer,
   timestamps, message, encoding and no signature.
6. Record each emitted `(facet_oid, main_oid)` and `(main_oid, facet_oid)` mapping in the staged
   metadata trees.

When an incremental target reaches a merge whose fork point predates the checkpoint, resolve the
fork's facet commit through `m2f`. If it is absent, walk the main DAG backwards up to the configured
bounded recovery limit, rebuild the missing segment from root, and only then continue incrementally.
A property test must prove that this produces the same facet OIDs as a complete rebuild. Do not use a
first-parent-only shortcut for the content DAG. First-parent traversal remains appropriate for the
period history because the current ACL store deliberately checks linearity after a boundary
(`server/crates/core/src/acl_store.rs:502-531`, `server/crates/core/src/acl_store.rs:739-815`).

### 4.7 Six event classes

1. **Normal content commit.** Diff once. For each impacted facet, filter changed subtrees and emit
   one deterministic commit when visible content or visible parent topology changes.
2. **`GRANT`.** Compute new periods. Reuse the checkpoint when semantic validity through L holds.
   The granting commit may add the current tree but never adds pre-grant history.
3. **`REVOKE`.** Invalidate every affected facet immediately. Rebuild from the earliest impacted
   period. Use changed-path Bloom filters to avoid scanning unrelated commits, with full traversal
   fallback.
4. **`moves_at` / visible-to-hidden rename.** If the move is retained by the period algorithm,
   rebuild from the move boundary because the old path must be masked in prior trees.
5. **Person added or removed in `.org/`.** A new person receives a new facet lazily or in the V1
   write fan-out. Removal immediately removes the identity-to-filter binding and denies all reads.
   Delete its facet namespace only after in-flight readers drain.
6. **OIDC account reassignment.** Resolve `(issuer, subject)` against the current `.org` directory
   on every request. Do not let a new person inherit the old person's facet. The reverse binding is
   invalidated before the next read.

The current directory resolution already refuses unlisted and name-taken identities
(`server/crates/gateway/src/proxy.rs:1350-1399`). The native gate must retain this behavior.

### 4.8 Update ordering and single-flight

After a new main head is accepted:

1. Compute one `git diff-tree --name-status -r -z` equivalent in `main.git`.
2. Update the in-memory reverse directory `path_prefix -> Vec<filter_hash>` from active facets.
3. For each prefix, deduplicate filter hashes and classify the event by current ACL semantics.
4. In V1, schedule every impacted hash. Use a bounded worker pool, with the pusher's facet at the
   highest priority and all other impacted facets before the write is reported complete when the
   selected operation is synchronous. For a large K, the response may be sent after the pusher's
   facet is committed while remaining facets are processed in a bounded background queue. The
   freshness gate still refuses stale or revoked facets.
5. Coalesce concurrent work with `OnceCell`/single-flight keyed by `(RepoKey, filter_hash, target)`. A
   second request awaits the same result instead of creating a competing ref transaction.
6. Never run Git projection work for a facet with no visible changed path.

The optional V2 threshold is `FACET_PROACTIVE_MAX_K=30`, but V1 behavior is all impacted facets at
write and must be benchmarked at K=1/10/100/500.

## 5. Freshness gate

### 5.1 Security contract

A facet is a cache. It is never an authorization source. Before exposing any facet ref, the gateway
must obtain the latest remote branch head and current caller identity/rules, then validate the facet
metadata against that state. The current implementation already treats a head as immutable and loads
rules at that exact head (`server/crates/core/src/acl_store.rs:1-20`, `server/crates/core/src/acl_store.rs:398-410`). The new gate makes
this explicit for all native reads.

### 5.2 Exact gate sequence

For `(tenant, repo, caller, branch, filter_hash)`:

1. Authenticate through `IdentityProvider::identify` and resolve the tenant through
   `TenantResolver::resolve`. Keep the current indistinguishable unauthorized/unknown repository
   response.
2. Check the GitHub branch snapshot with a bounded network operation. Do not use a facet watermark
   as the remote head. If the check fails, return a retryable 503 and expose no facet.
3. Fetch missing objects into `main.git` under the repository fetch lock. Verify the exact remote OID
   is present and is the branch H used for this request.
4. Read `.org/users.yaml`/`identities.yaml`, groups, and `.permissions` from `main.git` at H. Parse
   through the same `Acl::from_files` rules used by `AclStore` and resolve the caller's stable
   `(issuer, subject)` binding.
5. Compile `FacetPeriods` for the caller at H. Compare the canonical periods blob stored under the
   facet with the current rules **semantically through the facet watermark**. A raw `filter_hash`
   mismatch is not sufficient to reject a safe grant. A raw hash match is not sufficient if the
   directory binding changed.
6. Read `refs/facets-meta/<hash>/upstream/<branch>` and the namespace branch tip. Validate both OIDs,
   the periods blob, and the f2m/m2f mappings.
7. Choose one of the three decisions below.

The current `server/crates/gateway/src/proxy.rs` performs a similar re-evaluation when an advertised branch moved and checks
`permissions_changed` before reusing an old view (`server/crates/gateway/src/proxy.rs:2314-2407`).
The native gate replaces the ad hoc announcement retention with durable metadata and the same
fail-closed outcome.

### 5.3 Decisions

* **Serve now.** Current rules are semantically valid through the facet watermark, the caller is
  still bound to the same person, and the facet branch exists. It is safe to serve even if content
  lags H only when the product explicitly allows content lag. V1 defaults to update-first for a
  current branch, so this path is normally a hot cache hit at H.
* **Update first.** Rules widened or content advanced while no prior visible object became forbidden.
  Build the facet synchronously within `FACET_SYNC_BUDGET`, atomically publish refs, then serve. If
  the budget expires, return `503 Retry-After` rather than serving incomplete content.
* **Never serve.** A revoke, retained move, invalid rules state, removed/rebound identity, malformed
  metadata, missing namespace, or semantic mismatch that could expose hidden history. Rebuild
  synchronously if bounded and safe. Otherwise return `503 Retry-After`; return `403` immediately
  for a caller absent from or ambiguously bound in `.org`.

A facet that becomes completely empty after a revoke is valid as a state but has no branch tip. The
freshness gate must still record a valid `upstream` watermark and periods blob, then answer clone/fetch
with an empty advertisement or the same generic no-access response used today. It must never fall
back to the old non-empty facet.

### 5.4 Why semantic validity beats hash equality

Suppose a caller had no access through L and receives a grant at G > L. The current compiled filter
changes, but no previously built facet commit is forbidden. Requiring `filter_hash == old_hash` would
rebuild unnecessarily and can cause avoidable downtime. Conversely, a person can retain the same
compiled path expression while their account is rebound to a different directory identity. The gate
must compare rule outcomes and identity binding through the facet watermark, not just the hash.

A revoke is the opposite. The new rules may differ only in a group expansion that is not obvious in
the filter text, yet an old object may become forbidden. The semantic check therefore walks affected
period boundaries and uses the reverse path index to identify every potentially exposed facet.

## 6. Exact Git, Web, and MCP operations

This section is the implementation contract for the native replacement. The route set remains the
same as `Route` in `server/crates/gateway/src/proxy.rs:206-235`.

### 6.1 `GET /info/refs?service=git-upload-pack`

1. Parse the URL with the same single-service and path validation rules. Duplicate `service`
   parameters are 404, as today (`server/crates/gateway/src/proxy.rs:219-235`).
2. Authenticate Basic/OIDC credentials. Resolve tenant and repository only after authentication.
3. Obtain current branch heads from GitHub and synchronize `main.git`. Enforce the existing branch
   ceiling and require the default branch (`server/crates/gateway/src/proxy.rs:1857-1915`, `server/modules/reference-repository/src/lib.rs:802-839`).
4. Resolve the caller in `.org` at each branch head. A missing or ambiguous binding is hidden. A
   default-branch rule failure remains fail-closed; non-default invalid branches may be omitted as
   today (`server/crates/gateway/src/proxy.rs:2062-2135`).
5. Compile periods, calculate `filter_hash`, and run the freshness gate. Build/update the facet if
   required. Never advertise a stale namespace.
6. Build pkt-lines from the namespace branch refs. Invoke the equivalent of
   `git-upload-pack --stateless-rpc --advertise-refs` with:

   ```text
   GIT_DIR=/cache/<tenant>/<repo>/facets.git
   GIT_NAMESPACE=facets/<filter_hash>
   ```

   The process must see only `refs/heads/<branch>` in that namespace. Do not rewrite an advertisement
   from an unfiltered repository.
7. Record the exact announced branch tip, filter hash, branch, H, and caller stable identity in a
   bounded request record. This record protects the subsequent POST against an unadvertised want,
   while the durable freshness gate remains authoritative.
8. Return `Content-Type: application/x-git-upload-pack-advertisement`, `Cache-Control: no-store,
   private`, and `Vary: Authorization`. The current no-store helper sets these headers
   (`server/crates/gateway/src/proxy.rs:253-257`).

The advertisement must never include refs outside the caller namespace. A facet with no visible
branch returns the same generic no-access/empty response class as the current `BranchState::Empty`
handling (`server/crates/gateway/src/proxy.rs:2005-2023`, `server/crates/gateway/src/proxy.rs:2128-2145`).

### 6.2 `POST /git-upload-pack`

1. Read and decode the bounded body. Preserve `MAX_REQUEST_BODY`, timeout, gzip decoding, v0
   protocol refusal, and malformed pkt-line responses from the current implementation
   (`server/crates/gateway/src/proxy.rs:2250-2312`).
2. Parse every `want`. Each want must match a tip advertised to this caller, or a tip freshly
   recomputed by the current gate. An ancestor, hidden branch object, arbitrary reachable SHA, and
   object from another filter namespace are refused.
3. Re-run the freshness gate if the advertisement record is absent, expired, branch H changed, or
   rules changed. If a prior announcement exists, verify its branch H and identity before reuse.
4. Execute local upload-pack with these settings:

   ```text
   GIT_DIR=/cache/<tenant>/<repo>/facets.git
   GIT_NAMESPACE=facets/<filter_hash>
   git -c uploadpack.allowAnySHA1InWant=false \
       -c uploadpack.allowReachableSHA1InWant=false \
       -c uploadpack.allowTipSHA1InWant=false \
       -c uploadpack.allowFilter=false \
       upload-pack --stateless-rpc <facets.git>
   ```

   `allowFilter=false` enforces the triple barrier (`allow*SHA1InWant=false` plus exact-tip wants)
   so `--filter=blob:none` clients safely fall back to a full filtered-tree clone instead of
   issuing lazy promisor blob-OID fetches that would violate exact-tip isolation.
5. For `--depth=1`, pass the shallow request to the namespace upload-pack and ensure only commits
   reachable from the advertised facet tip are sent. For `--filter=blob:none`, Git falls back cleanly
   to a full view clone within the namespace, never exposing hidden trees or commits.
6. Stream the child stdout. On client disconnect, kill the child after a bounded grace interval.
   Concurrent repack keeps old packs until the stream closes. The current stream supervisor pattern
   (`server/crates/gateway/src/proxy.rs:496-610`) should be reused without Josh-specific staging.
7. Return only `Content-Type`, `Content-Encoding` where negotiated, `Cache-Control: no-store,
   private`, and `Vary: Authorization`. Never expose upstream GitHub response bodies.

The three independent barriers against alternates leakage are required. Namespace scoping limits refs,
upload-pack `allow*SHA1InWant=false` rejects arbitrary wants, and the gateway validates every want
against the caller's signed/remembered announcement and current rules. A failure of any one barrier
must still leave the other two in place.

### 6.3 `GET /info/refs?service=git-receive-pack`

1. Authenticate, resolve tenant, synchronize the latest branch snapshot, and resolve the caller in
   `.org` at each branch's exact head.
2. Run the freshness gate for every writable branch. A read-only caller receives the generic 403.
3. Advertise only branches on which the caller has write permission or branch-admin permission under
   the current rules. The current implementation iterates branches, loads `rules_at(head)`, resolves
   the person, computes the branch filter and returns only visible tips
   (`server/crates/gateway/src/push.rs:134-198`).
4. Build the advertisement from the caller's facet namespace. For an empty facet, advertise the
   zero ID only when Git's create-branch protocol requires it. Never advertise a full `main` tip.
5. Do not advertise push options. Keep `side-band-64k` and `report-status` negotiation compatible.
6. Use `Cache-Control: no-store, private` and `Vary: Authorization`.

### 6.4 `POST /git-receive-pack`: complete push algorithm

#### 6.4.1 Admission and body handling

The current order is security-sensitive and remains normative.

1. Parse the declared content length and reject over-limit bodies before reading them
   (`server/crates/gateway/src/push.rs:333-353`).
2. Treat Git's four-byte `0000` pre-flight as a no-permit access probe, not a counted push
   (`server/crates/gateway/src/push.rs:354-357`, `server/crates/gateway/src/push.rs:446-449`).
3. Resolve whether the caller may write somewhere using current/default rules. This check only sets
   a small body cap for an obvious no-write caller. It is not authoritative for the target branch
   (`server/crates/gateway/src/push.rs:359-365`, `server/crates/gateway/src/push.rs:642-714`).
4. Read the complete body to a private 0700 staging directory before taking the repository write
   lock. A no-write caller is refused after the reduced cap, and a malformed/too-large body never
   reaches GitHub (`server/crates/gateway/src/push.rs:366-430`).
5. Decode gzip if negotiated, parse pkt-lines and exactly one command. Refuse push options, invalid
   refs, shallow pushes, tags, and multi-ref pushes before indexing the pack
   (`server/crates/gateway/src/push.rs:450-519`).
6. Count the rate limit only after body and command checks pass (`server/crates/gateway/src/push.rs:520-529`). Hold the push
   permit through the final response. Keepalive begins only after the body is fully read
   (`server/crates/gateway/src/push.rs:531-567`).

#### 6.4.2 Acquire lock and resolve latest H

The engine then acquires the per-repository FIFO write lock with `push_queue_secs`. This lock is
shared with main synchronization and facet ref publication. The current queue and timeout are at
`server/crates/gateway/src/push.rs:728-756`.

After the lock is acquired, perform this exact sequence, with no cached facet substituted:

1. Query GitHub branch heads **uncached** (never substitute a cached head check or webhook on the
   push path). A webhook is a read-side hint only. The implementation must issue a fresh remote OID
   check under the write lock before authorizing any push.
2. Fetch that OID and all required objects into `main.git`, under the fetch lock, and verify that
   `refs/heads/<branch> == H` locally. If GitHub returns a newer OID during fetch, repeat the check
   before continuing. The result is the exact `H` for this push.
3. Load the rules at H, including all `.permissions` and `.org` files. Never load rules from the
   pushed commit. The current code obtains `branches_locked`, then `rules_at(&head)`, `all_paths_at`
   and `rights_files_at` before comparing the old SHA (`server/crates/gateway/src/push.rs:765-858`).
4. Resolve the caller's directory identity at H. A caller removed or rebound 100 ms earlier is
   unauthorized here, even if their old facet remains valid and even if their `GET info/refs` was
   successful.
5. Compute the caller's current facet periods at H and locate its branch namespace and tip.

This is the critical latest-commit/previous-commit guarantee. A rights change pushed directly to
GitHub just before `POST` is seen by the fresh head check, fetched into `main.git`, parsed at H, and
used for all permission checks. A stale `filter_hash` or cached announcement cannot authorize the
write.

#### 6.4.3 `cmd.old` and the previous commit check

For an ordinary update, the gateway obtains the caller facet tip `V` at H and verifies:

```text
cmd.old == V
```

The current code fetches the pinned caller view, verifies the fetched tip, computes
`expected_old = base.unwrap_or(ZERO_ID)`, and refuses `Code::FastForward` on mismatch
(`server/crates/gateway/src/push.rs:869-903`). Native V1 performs the same check against the
namespace branch tip, with the `f2m` mapping available for replay.

The important invisible-advance case is safe and accepted. Suppose the caller's last facet commit
is `V`, and `f2m[V] = H_prev`. GitHub then advances main from `H_prev` to `H` with a commit that
changes only a hidden path. The caller's facet tip remains V, so `cmd.old == V` still passes. The
engine verifies `H_prev` is an ancestor of H, loads rules at H, and replays the client's visible
commits onto H's full tree. The hidden change is retained in H. The pusher's new facet commit can
still equal `cmd.new` because commit metadata and visible tree replay are deterministic.

This is different from a changed visible view. If a grant, revoke, move, or identity change makes
`V` semantically stale, the freshness gate rebuilds or refuses before the push. If the caller submits
an old V after that rebuild, `cmd.old != current facet tip` and the push receives `fast-forward`.

For `cmd.old == ZERO_ID`:

* If the branch is absent and `cmd.new != ZERO_ID`, run branch creation. Select a visible source
  branch deterministically, validate every commit with rules at the source head, and publish with
  `--force-with-lease=refs/heads/<B>:`.
* If the branch exists, zero old is a non-fast-forward and is refused.
* A zero new is deletion. The default branch is always refused. A non-default branch requires a
  branch-local repository admin and an exact old facet tip, then uses a lease on H.

The current branch routing and deletion/creation branches are at `server/crates/gateway/src/push.rs:784-803`,
`server/crates/gateway/src/push.rs:1368-1457`, and `server/crates/gateway/src/push.rs:1564-1685`.

#### 6.4.4 Pack, ancestry, and permissions

After the previous-commit check:

1. Index the received pack strictly and reject missing objects or a non-commit `cmd.new`
   (`server/crates/gateway/src/push.rs:906-927`).
2. Verify `cmd.new` descends from the facet tip. Ordinary updates are fast-forward only.
3. Reject every new commit with more than one parent. The existing code enumerates commits in
   reverse topological order and returns `Code::Merge` for multi-parent history
   (`server/crates/gateway/src/push.rs:1031-1057`).
4. Preserve the current guarded rewrite policy for non-default branches. Only a branch-local admin
   with a full view can rewrite, and the rewrite must have a bounded common upstream anchor
   (`server/crates/gateway/src/push.rs:929-1030`).
5. For each commit oldest-first, compute exact changes and construct `acl::push_policy::PushCommit`.
   Run `check_push` once for the whole sequence. It evaluates all roles at H, not at a state
   introduced by the push (`server/crates/acl/src/push_policy.rs:1-15`, `server/crates/acl/src/push_policy.rs:542-606`).
6. Enforce write permission for every changed path, hidden-prefix and case/Unicode collision
   refusal, symlink/gitlink refusal, path-size bound, permission-file validity, `.org` rules, and
   the 64 KiB permission-file limit (`server/crates/acl/src/push_policy.rs:29-36`, `server/crates/acl/src/push_policy.rs:610-721`).
7. Enforce same readers for every path in one commit, except a valid exact move sequence
   (`push_policy.rs:724-759`). This prevents commit messages and diffs from crossing readers.
8. If any refusal exists, return all-or-nothing with bounded refusal lines. Do not write main or any
   facet.

#### 6.4.5 Deterministic replay onto H

Once validation passes, create a private replay object database that borrows the checked push objects
and `main.git` objects. It must not expose unfiltered H to the caller staging repository. The current
two-repository guard is explicit at `server/crates/gateway/src/push.rs:1080-1104`.

For each pushed commit, create a main commit whose first parent is H for the first commit and the
previous replayed commit thereafter. Copy the exact timestamps, message and encoding, and write the
authenticated identity as author and committer (Q-67). Preserve all hidden subtrees from H and overlay only validated changed paths from the
client. Remove `gpgsig` if present. Verify every overlay blob/tree/gitlink exists in the private push
object store or `main.git` alternates before writing.

The replay result is `C`. The pusher facet is projected from H through C. V1 requires
`facet_tip == cmd.new` for an accepted ordinary push that already declares the recorded identity. If permissions changed in the pushed commit and
therefore the pusher's projection cannot have the same tip, accept the upstream write, publish the
new facet under its new filter hash, and return the fixed `VIEW_DIFFERS` warning. The warning is the
native replacement for `view_check`, which currently only logs/memoizes a mismatch
(`server/crates/gateway/src/push.rs:2109-2143`).

#### 6.4.6 Conditional upstream write and race proof

Write exactly once with:

```text
git push --porcelain --no-verify \
  --force-with-lease=refs/heads/<branch>:<H> \
  <github-url> <C>:refs/heads/<branch>
```

The current argument construction and no-retry behavior are at `server/crates/gateway/src/push.rs:1147-1193`. The lease is
not `cmd.old`, not the facet tip, and not the earlier advertisement head. It is the exact H read
under the write lock immediately before validation.

Race proof:

* If a direct GitHub push or PR merge changes the branch from H to H2 before the CAS reaches GitHub,
  GitHub rejects the lease. The gateway reads back H2 and returns `fast-forward`; C is not written.
* If a rights revoke is included in H2, the CAS still fails. The next push resolves rules at H2 and
  cannot reuse the old write authorization.
* If the CAS succeeds at H, a later revoke is a new commit after C. The write was authorized under
  the exact pre-push rules H. The next read freshness gate rebuilds/invalidates the affected facets.
* A network timeout after the request may have applied C. The gateway never reports a refusal from
  the transport result alone. It performs bounded uncached read-back.

#### 6.4.7 Keepalive, read-back, and outcome

Keepalive behavior remains the current contract. If `side-band-64k` is negotiated and processing
exceeds the configured interval, send the empty data-band packet every interval while the task runs
(`server/crates/gateway/src/push.rs:309-311`, `server/crates/gateway/src/push.rs:543-567`, `server/crates/gateway/src/push.rs:2292-2295`). Once the write starts, a disconnected client does not
cancel the write task.

After every write attempt, successful, failed, timeout, or interrupted, read the upstream branch tip
uncached. Use `READ_BACK_BUDGET = 10s`, first delay 250 ms, max delay 2 s, two spaced H reads before
classifying a stale refusal, `ANCESTRY_MAX_COMMITS = 100`, and `ANCESTRY_MAX_BYTES = 50 MiB` for
relationship checks. These constants and semantics are at
`server/crates/gateway/src/push.rs:97-112`, and the read-back loop is at
`server/crates/gateway/src/push.rs:1201-1275`. `ANCESTRY_MAX_BYTES` is currently test-gated in the
upstream implementation, so V1 must make the same 50 MiB bound an explicit production configuration.

Classify:

* G == C, or G is a bounded descendant of C: accepted.
* Write reported failure but G contains C: accepted with a warning.
* G is H for the required repeated reads and the upstream provided a refusal: classify conflict,
  token denial, upstream policy, or unknown using only the machine status line. Never relay raw
  upstream text.
* G moved beyond H without C, G cannot be related within bounds, or no answer arrives: `push outcome
  unknown`, never a false refusal. The current fixed message is `server/crates/gateway/src/push.rs:85-96`.

#### 6.4.8 Atomic local publication and fan-out

After accepted read-back:

1. Fetch/read-back G into `main.git` and verify the local branch equals G.
2. Project the pusher's facet from its checkpoint to G, or rebuild if rules changed. Verify
   `new_facet_tip == cmd.new` unless the rights change intentionally changes the pusher view.
3. Publish `main.git` branch refs, pusher facet branch, watermark, periods, f2m and m2f in one
   repository transaction under the write lock. **Pre-unlock revocation fence:** if the pushed
   commit narrowed rights, removed a directory member, reassigned an OIDC binding, or introduced a
   retained visible-to-hidden move, synchronously mark every affected `filter_hash` as `Never serve`
   in the in-memory gate table *before* releasing the write lock, eliminating any sub-millisecond
   race window between lock release and background rebuild start. The upstream CAS is already
   complete, so local publication cannot make GitHub roll back.
4. Release the write lock only after the pusher namespace is durable and any revocation fence is
   armed. Return the client response.
5. V1 updates all other impacted facets with bounded parallelism. If a background update fails,
   retain the stale metadata and make the freshness gate refuse it. A revoke stays blocked until its
   atomic rebuild completes.

### 6.5 Out-of-band GitHub changes

PR merges and direct pushes are detected by webhook plus polling. The webhook handler records only a
hint and a target repository. The next request performs a fresh head check, fetches the exact delta,
and computes the one path diff. If rules changed, classify grant/revoke/move and update or invalidate
facets. If content changed only, use checkpoints. If the remote branch disappeared, delete local
branch refs and all corresponding facet branch refs transactionally.

### 6.6 Web application, API, and MCP reads

Current web server code reads GitHub directly. `web/lib/github.ts` obtains branch heads with
`headSha`, recursively reads trees, and reads raw file content by SHA (`web/lib/github.ts:24-118`).
`web/lib/server/reader.ts` builds a GitHub `RepoSource` from an installation token and calls
`resolveReaderCore` (`web/lib/server/reader.ts:57-74`). MCP wires `loadReaderContext`, `rawBlobText`, and `rawText`
(`web/lib/server/mcp.ts:39-44`). This bypasses the gateway and must change for SEC-29.

The target web/API/MCP flow is:

1. Authenticate the web/MCP caller and resolve workspace membership as today.
2. Call a server-side native facet reader with the caller's issuer/subject, tenant, repository,
   branch, and optional path.
3. Run the same freshness gate as Git Smart HTTP. The web layer must not trust a `commit` supplied by
   the browser or reuse a different caller's model cache.
4. Read trees/blobs only through `facets.git` with `GIT_NAMESPACE`. A hidden or missing path returns
   the same response to avoid existence leaks.
5. Return the facet commit and path metadata. Search indexes are keyed by facet blob OID and may be
   shared only when the caller's facet proves visibility.
6. For writes to `.permissions` or `.org`, retain the existing web preview/CAS workflow, but send the
   resulting Git commit through the gateway push path or a signed internal equivalent. The write is
   still validated at H and projected to facets after GitHub CAS.

`web/app/explorer.tsx` already states that file text is rendered server-side after checking the
person's own rights (`web/app/explorer.tsx:68-71`). The implementation must make the facet the
server-side source so this property is true by construction. No web route may call
`web/lib/github.ts` for repository content after cut-over. GitHub API access remains for installation
management and administrative write preparation only.

## 7. Security model and defense in depth

### 7.1 Alternates threat model

`facets.git/objects/info/alternates` points to `main.git/objects` so each blob is stored once. This
means the physical object directory contains hidden commits, trees and blobs alongside visible
objects. Alternates are therefore a storage optimization, never a permission boundary.

Threats include a client asking for a hidden main OID, a namespace traversal bug exposing another
filter, a stale facet surviving a revoke, an upload-pack configuration enabling arbitrary SHA wants,
and a ref race during repack.

Three independent barriers are mandatory.

1. **Namespace barrier.** Every serving child receives `GIT_NAMESPACE=facets/<filter_hash>` and
   `GIT_DIR=facets.git`. The client sees only the namespace's branch refs. Metadata refs are outside
   the namespace and use a separate process path.
2. **Upload-pack barrier.** Set `uploadpack.allowAnySHA1InWant=false`,
   `uploadpack.allowReachableSHA1InWant=false`, and `uploadpack.allowTipSHA1InWant=false` for every
   child. Do not inherit a system/global Git config. The current staged multi-want implementation
   demonstrates the required hardening keys (`server/crates/gateway/src/proxy.rs:2585-2602`).
3. **Gateway want barrier.** Parse every want and require an exact tip in the caller's current or
   remembered announcement, with branch H and identity revalidation. The current implementation
   refuses unadvertised wants and rechecks moved permissions (`server/crates/gateway/src/proxy.rs:2314-2424`).

A hidden object may physically exist in the alternate store while remaining unreachable through all
three serving controls. Security tests must attempt to fetch it by full SHA, abbreviated SHA, an
ancestor, a reachable hidden commit, a tree path, a gitlink, and a multi-want request.

### 7.2 Revocation and directory changes

On a revoke, the engine marks every affected filter namespace `Never serve` before beginning a
rebuild. It may leave old objects on disk, but no ref or upload-pack request can reach them. Once
readers drain, old namespaces and mappings are deleted. A person removed from `.org` is denied before
facet lookup, and their identity-to-filter record is removed. A reassigned OIDC subject cannot use
its previous namespace because the key includes issuer and subject only for the request binding, and
the current directory maps it to a different person.

Concurrent push and revoke follows the same H/CAS proof as §6.4.6. If revoke lands before the CAS,
the lease fails. If it lands after, the write was authorized at H and the revoke invalidates reads
from the new tip.

### 7.3 Branch and tenant isolation

Tenant and repository path validation follows `RepoPath::parse` and the current reference path
constructor (`server/crates/core/src/types.rs:36-79`, `server/modules/reference-repository/src/lib.rs:702-731`). Every lock, cache key, reverse index, mapping tree, and namespace includes `RepoKey`.
A facet namespace from repository A must never be opened with repository B's `GIT_DIR`.

The default branch cannot be deleted. Non-default deletion requires branch-local admin. Tags,
notes outside engine metadata, and arbitrary refs are not client-visible or writable. Branch limits
remain enforced before serving (`server/crates/gateway/src/proxy.rs:1864-1883`).

### 7.4 Process and filesystem hardening

* Run upload-pack and all Git helper children as the unprivileged gateway user.
* Set a private working directory and a minimal environment. Explicitly set `GIT_DIR`,
  `GIT_NAMESPACE`, `GIT_CONFIG_NOSYSTEM=1`, and safe object directory values.
* Set `RLIMIT_FSIZE`, CPU, address-space, and process-count limits for staging and ancestry checks.
* Use private 0700 staging directories, delete them on success, refusal, error, and disconnect.
* Never log authorization tokens, raw upstream errors, hidden paths, or hidden object IDs.
* Use fixed public errors for unknown, missing, and unauthorized paths.
* Keep `Cache-Control: no-store, private` and `Vary: Authorization` on all Git and content responses.

## 8. Tests, benchmarks, and implementation roadmap

### 8.1 Three-way property test

Generate deterministic repositories from a seed containing linear commits, branches, merges,
`GRANT`, `REVOKE`, `moves_at`, directory additions/removals, OIDC reassignments, symlink/gitlink
attempts, and commits that touch only hidden paths. For each seed and each person:

1. Build a facet incrementally commit by commit using checkpoints.
2. Delete the facet and rebuild from root to the same main head.
3. Run Josh as an oracle with the equivalent compiled filter and compare every resulting tree.

The following must be byte/OID equal:

```text
incremental facet commit sequence
== from-scratch facet commit sequence
and for every emitted commit, facet tree == Josh tree
```

Compare author/committer identities, timestamps, messages, parent order, omission of empty commits,
period boundary masks, and visible blob IDs. Assert that no hidden main object is reachable from the
facet namespace with `git rev-list --objects --all` under `GIT_NAMESPACE`.

For every accepted push, assert `pusher_facet_tip == cmd.new`, unless the test pushes another declared
author (then compare with the rewritten copy) or intentionally changes the pusher's own rights and expects the fixed `VIEW_DIFFERS` warning. Assert the old hidden main
commit remains in `main.git` and is retained in the replayed full tree.

### 8.2 Deterministic 500-facet synthetic repository

Add `tests/facet-engine/synthetic` with a seedable generator. The generator must create 400–500
persons and 500 active facets, with stable names and stable commit order. Use a deterministic PRNG
such as `ChaCha20Rng::seed_from_u64(seed)` and record the seed in every benchmark result.

Generate this rule/data matrix:

* Root super-admins and nested groups with group membership inheritance.
* Exclusive team folders for engineering, HR, legal, finance, and operations.
* Cross-team folders shared with exactly 10, 100, and 500 people.
* Individual `files:` grants for at least 100 users, including a file that is private inside an
  otherwise readable folder.
* Closed folders (`inherit: false`) nested three levels deep.
* Members with no rights, pending identities, and invalid/reassigned OIDC subjects.
* Add/remove users and groups in `.org`, including account reassignment to another person.
* Exact `git mv` operations from visible to hidden folders and hidden to visible folders.
* Commits that change only `.permissions`, only `.org`, only visible content, and only hidden content.
* At least 200,000 main commits in the one-month profile and a 2,000,000-commit reduced-content
  profile for long-history benchmarks. Keep blob payloads bounded and reuse deterministic content so
  object count, not random data, controls the profile.

The test harness communicates **only through Git**:

```text
git clone <gateway>/<tenant>/<repo>.git
git fetch --depth=...
git pull --rebase
git push <gateway> refs/heads/<branch>
git ls-remote <gateway>/<tenant>/<repo>.git
```

It must not call the web UI, GitHub REST API, MCP endpoint, or an internal database. The upstream
fixture may be a local bare Git repository behind the native gateway. Josh is invoked only by the
oracle comparison process, never by the client protocol path.

### 8.3 Benchmark and authorization matrix

For each case record p50, p95, p99 latency, throughput, peak RSS, CPU, `main.git` bytes,
`facets.git` bytes, alternate bytes, graph bytes, packfile count, single-flight queue depth, and
number of projected commits. Capture cold-cache and warm-cache runs, one Writer and K Readers.

#### Grants

Run `GRANT` affecting exactly 1, 10, 100, and 500 people. Verify:

* V1 updates every impacted facet at write, with zero Git work for unaffected facets.
* The pusher's `cmd.old` remains a valid facet tip and ordinary pushes stay fast-forward.
* No history before the grant becomes visible.
* K=1/10/100/500 timings are reported separately and compared with the optional K≤30 threshold.
* The 500-person common-folder case does not silently switch to lazy behavior in V1.

#### Revokes

Run `REVOKE` for 1, 10, 100, and 500 people. Verify:

* The freshness gate blocks each revoked namespace immediately before rebuild.
* No revoked object is reachable by full SHA, abbreviated SHA, `git log`, shallow fetch, or partial
  clone.
* Rebuild time and memory are recorded with `commit-graph --split --changed-paths` enabled and with
  Bloom-filter fallback forced.
* A completely empty facet is represented safely and never replaced by a stale non-empty one.

#### Content and path events

Cover add, modify, delete, and `git mv` for files and folders, including visible-to-hidden moves,
closed-folder creation, individual `files:` changes, symlinks, gitlinks, and case/Unicode collisions.
Compare exact refusal codes and messages against `server/crates/acl/src/push_policy.rs:465-759`.

#### Adversarial pushes and reads

Run concurrent authorized pushes from 1, 10, 100, and 500 people. Run refused pushes for hidden
paths, the exact latest-H revoke 100 ms before POST, mixed-reader commits, non-fast-forward updates,
invalid `.permissions`, invalid `.org`, shallow pushes, merge commits, arbitrary wants, and stale
announcements. Run fetch deltas of +1 and +500 main commits, cold clone, warm clone, and repeated
partial clone. Compare every authorization answer, advertised SHA, fetched tree, and refusal line
against the Josh oracle and the native three-way property result.

### 8.4 Objective Go/No-Go thresholds

The team must publish measured thresholds in CI configuration before the cut-over. The following are
minimum release gates for the 500-facet profile:

* Zero authorization leaks in 100,000 randomized want/path attempts, including zero hidden-object
  reachability.
* 100% equality of incremental and from-scratch facet OIDs for all property seeds.
* 100% equality of native trees and Josh-oracle trees for the supported ACL corpus.
* 100% accepted ordinary pushes satisfy `new_facet_tip == cmd.new`.
* Zero false push refusals in the invisible-main-advance case and zero accepted pushes after a revoke
  has become H.
* No unbounded queue, process, or memory growth over a 24-hour mixed benchmark.
* p99 clone/fetch and p99 push/read-back latency are no worse than the agreed launch SLO, with the
  SLO recorded next to the benchmark artifact.
* Disk remains below 60% of the smallest production volume during a full repack and rebuild.
* Packfile count remains bounded by the configured maintenance policy, with no Josh 32-pack ceiling.
* V1 K=500 write fan-out either meets the launch SLO or is explicitly rejected for launch with a
  documented decision to enable V2 lazy fan-out. The system must not enable lazy behavior silently.

### 8.5 Five implementation phases

#### Phase 1 — storage and native policy

Create `facet-engine`, `MainRepository`, `FacetRepository`, native `gix` object/ref access,
`main.git` synchronization, alternates, metadata schemas, and commit-graph/MIDX maintenance.
Port `AclStore` reads from `main.git` while retaining `server/crates/acl` behavior. Exit when rules,
branches, exact renames, and all paths at H match the current reference repository tests.

#### Phase 2 — deterministic projection and oracle

Implement `filter_tree`, commit rewriting, periods, checkpoint validation, m2f/f2m, linear histories,
merges, moves, and from-scratch rebuild. Add the three-way property suite and the 500-facet
synthetic generator. Exit only when all OID/tree comparisons are identical for the seeded corpus.

#### Phase 3 — native gateway reads and freshness gate

Refactor `server/crates/gateway/src/proxy.rs` routes to local namespaced upload-pack, exact want validation, shallow/partial
clone handling, freshness decisions, no-store headers, and Web/API/MCP facet readers. Keep a
feature-gated Josh oracle endpoint for tests only. Exit when E2E Git clone/fetch and SEC-29 web/MCP
read tests use no Josh runtime.

#### Phase 4 — push integration and V1 fan-out

Port the current `push.rs` admission and checks without changing `acl::push_policy`. Implement
latest-H acquisition, rules-at-H, `cmd.old` previous-commit check, deterministic replay, exact
`--force-with-lease`, keepalive, read-back, pusher invariant, atomic metadata transaction, and
all-impacted-facets-at-write fan-out. Run adversarial race tests and the K=1/10/100/500 benchmark.
Exit when every push property and objective threshold passes.

#### Phase 5 — clean break and removal

Delete runtime `josh-proxy`, `josh-pool`, `maintenance.rs`, policy-Josh URL compiler, and `mirror/`.
Remove Josh image layers, environment variables, leases, hardening checks, and 32-pack references from
`dist/`, `infra/`, tests, and documentation. Keep Josh only in the oracle test toolchain. Update
`CLAUDE.md`/architecture references and verify the production image contains only the Rust gateway,
Git helpers, and native facet engine. Exit when a production smoke test exercises clone, fetch, push,
web read, MCP read, revoke, recovery from deleted `facets.git`, and a concurrent repack.

## 9. Gap & Edge-Case Audit

This is the requested Spec Completeness & Edge-Case Audit and is part of the implementation acceptance criteria.

### 9.1 Push versus out-of-band revoke

**Risk:** a rights revoke lands on GitHub between an advertisement and a push. **Lock:** POST takes
the per-repository lock, performs a fresh remote head check, fetches H, parses rules at H, checks
`cmd.old`, and uses `--force-with-lease=<H>`. If revoke is before CAS, CAS fails. If after CAS, the
new tip invalidates facets before the next read. A cached facet never authorizes a push.

### 9.2 Facet becomes empty after revoke

**Risk:** deleting a branch ref or falling back to an old tip could serve revoked objects. **Lock:**
empty is a valid projected state with a watermark and periods blob but no visible branch tip. The gate
returns an empty/no-access response, never an old namespace. Namespace deletion waits for readers.

### 9.3 Repack/GC concurrent with upload-pack

**Risk:** a reader opens a pack while GC deletes it. **Lock:** repack publishes new packs and MIDX
atomically, retains old packs until active child processes close, and prunes only after a grace period
under the Writer lock. Upload-pack streams are tracked. Startup verifies graph/MIDX consistency and
falls back to traversal.

### 9.4 Multi-branch f2m/m2f evolution

**Risk:** one namespace serves several branches while a shared mapping tree is updated by concurrent
branch builds. **Lock:** mappings are immutable content-addressed trees staged per transaction. The
transaction updates all branch watermarks and both mapping roots together. Each mapping key includes
its main commit OID, and branch-local ancestry checks use the branch's `upstream/<branch>` watermark.
A concurrent build is single-flighted by `(repo, filter_hash)` and target generation.

### 9.5 Removed current ceilings

**Risk:** deleting `MAX_CHAIN_WALK=200,000`, `MAX_FILTER_LEN=32 KiB`, or `MAX_RIGHTS_LOG=5,000`
without replacement creates unbounded work or changes fail-closed behavior. The current definitions are
`server/crates/core/src/acl_store.rs:45-50`, `server/crates/acl/src/periods.rs:32`, and the push
relationship bound is `ANCESTRY_MAX_BYTES` at `server/crates/gateway/src/push.rs:108-112`. **Lock:**
these values become explicit engine budgets: `MAX_HISTORY_COMMITS`, `MAX_RULE_BYTES`, `MAX_PERIODS`,
and `MAX_REBUILD_WALL_TIME`, configured per deployment and measured. Exceeding a budget returns a bounded
503 or triggers a full rebuild queue, never a wider view. The native engine does not need a URL filter
length ceiling, but keeps serialized period and memory bounds.

### 9.6 Loss or reconstruction of `facets.git`

**Risk:** a damaged facet repository causes either downtime or stale access. **Lock:** GitHub/main.git
is authoritative, metadata validates every checkpoint, and `facets.git` is reconstructible. On missing
or corrupt facets, the gate returns `503 Retry-After`, runs a from-scratch rebuild from `main.git`,
and serves only after atomic metadata publication. A restored snapshot is treated as untrusted until
its periods hash and mappings validate.

### 9.7 Other audited edges

* **No `.org` directory:** caller is denied, never treated as an implicit admin.
* **Invalid current rules:** default branch fails closed with 503, matching `RulesError::Invalid`;
  no previous valid rules fallback (`server/crates/core/src/acl_store.rs:54-90`).
* **Remote branch deletion:** remove local branch and facet refs transactionally; no stale ref is
  advertised.
* **Merge after a period boundary:** reject the period view or rebuild with explicit DAG mapping;
  never splice hidden history. This matches the current `ViewError::NonLinear`
  (`server/crates/core/src/acl_store.rs:154-173`, `server/crates/core/src/acl_store.rs:515-531`).
* **Account reassignment:** invalidate the old binding before resolving the new one, even if both map
  to the same filter hash.
* **Partial-clone object request:** filter negotiation cannot bypass exact want authorization.
* **Crash after upstream CAS:** read-back decides outcome and startup reconciliation fetches the
  branch before publishing local facet refs.
* **Client disconnect:** before write start, cancel and write nothing. After write start, finish,
  read back, publish outcome, and log it, as current keepalive behavior requires.

## 10. Implementation checklist

Before merging the clean break, verify all of the following in code review:

- [ ] `FacetEngine` has no SQL, sled, or external metadata service dependency.
- [ ] `/cache/<tenant>/<repo>/main.git` and `facets.git` are on persistent local block storage.
- [ ] `objects/info/alternates` is one-way from facets to main and never exposed to clients.
- [ ] Namespace, upload-pack config, and gateway want checks are all present.
- [ ] `periods`, `upstream`, `f2m`, and `m2f` refs are included in one ref transaction.
- [ ] No main OID is present in a facet commit object.
- [ ] `cmd.old` is checked against the caller facet tip at latest H.
- [ ] Rules are loaded at H before the pushed commit is inspected for authorization.
- [ ] Invisible main advances preserve the caller facet tip and replay hidden H content.
- [ ] CAS uses `--force-with-lease=refs/heads/<branch>:<H>` exactly once.
- [ ] Read-back uses the bounded `READ_BACK_BUDGET` and returns unknown on uncertainty.
- [ ] V1 updates all impacted facets at write and measures K=1/10/100/500.
- [ ] Revoke invalidates before rebuild and empty facets never fall back to old content.
- [ ] Web/API/MCP content reads no longer call GitHub repository-content endpoints.
- [ ] Josh appears only in oracle tests and not in the production image or runtime graph.
- [ ] Synthetic 500-facet, property, race, security, repack, recovery, and Go/No-Go suites pass.
