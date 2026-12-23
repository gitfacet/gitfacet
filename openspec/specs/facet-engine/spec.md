# facet-engine — specification

## Purpose

Define the native Rust `FacetEngine` that replaces runtime Josh for materialized, caller-specific
Git facets. This capability is the traceability contract for
[`docs/design/materialized-facets/spec.md`](../../../docs/design/materialized-facets/spec.md),
sections 3–9. GitHub is authoritative for upstream history. Josh MAY run only as a test oracle.

## Requirements

### Requirement: Native repository layout and storage

The engine SHALL store each repository below `/cache/<tenant>/<repo>/` with `main.git/` as the
complete fetched upstream repository and `facets.git/` as the filtered object and ref repository.
The path components MUST be validated as `RepoPath` components and MUST NOT escape the tenant
directory. Active storage MUST be a persistent local block volume. S3, FUSE, tmpfs and NFS
multi-writer storage MUST NOT be in the active read or write path.

`facets.git/objects/info/alternates` SHALL point one way to `../main.git/objects`. No client-facing
process may expose that path or open `main.git` as its serving `GIT_DIR`. `main.git` is authoritative
for fetched upstream objects and branch heads. `facets.git` is reconstructible.

#### Scenario: isolated repositories

- **GIVEN** tenants `a` and `b` use the same gateway
- **WHEN** a request for tenant `a` attempts a repository path traversal or an object from `b`
- **THEN** the request is refused without opening `b` and no object or path detail is disclosed

### Requirement: Namespaced facet refs and metadata

Every client branch SHALL be stored as
`refs/namespaces/facets/refs/namespaces/<filter_hash>/refs/heads/<branch>`. The engine MUST store
`refs/facets-meta/<filter_hash>/upstream/<branch>`, `periods`, `f2m` and `m2f` outside the client
namespace. The upstream ref SHALL point to a commit in `main.git`, never to text.

The facet namespace MUST contain no tags or arbitrary client refs. Metadata is protected from
client upload-pack and is readable only by the engine's validation path.

#### Scenario: namespace advertisement

- **GIVEN** a facet has `main` and `feature/x` heads and the upstream has a tag
- **WHEN** the gateway advertises upload-pack refs
- **THEN** only the facet heads and the authorized `HEAD` symref are advertised
- **AND** the tag and metadata refs are absent

### Requirement: Canonical periods codec

`FacetPeriods` SHALL be encoded as a single Git blob beginning with the exact bytes
`GF-FACET-PERIODS\0v1\0`, followed by a big-endian count and length-prefixed, canonically sorted
period rules. Each rule MUST encode its start main OID, flags, 32-byte rule ID and sorted
`include_dirs`, `include_files` and `exclude_paths` lists. The initial start OID SHALL be 20 zero
bytes. `filter_hash` SHALL be SHA-256 of the canonical UTF-8/length-prefixed serialization.

Readers MUST validate header, bounds, OID lengths, flags, ordering and recomputed hash before
trusting a periods blob. Malformed, untrusted or mismatched periods MUST fail closed.

#### Scenario: malformed metadata

- **GIVEN** a periods blob has unsorted paths or a hash different from its namespace
- **WHEN** the freshness gate reads it
- **THEN** the facet is unavailable and is rebuilt or returns `503 Retry-After`

### Requirement: Fan-out mappings

`f2m` and `m2f` SHALL be Git trees with two-byte hexadecimal fan-out directories and 20-byte raw OID
leaf blobs. `f2m` maps facet commit OID to main commit OID. `m2f` maps main commit OID to facet commit
OID. Mapping trees MUST be content-addressed and staged with the branch update. A missing mapping
MUST trigger bounded lineage recovery or a rebuild, never a guessed parent.

#### Scenario: mapping lookup

- **GIVEN** a merge projection needs the facet parent for a known main OID
- **WHEN** `m2f` has no entry for that OID
- **THEN** the engine walks or rebuilds within its configured bound and refuses to serve if recovery
  cannot prove the mapping

### Requirement: Atomic ref transaction

For every projection update, the engine MUST stage all objects, fsync them and publish the facet
branch, upstream watermark, periods and both mapping roots in one Git ref transaction with old-OID
checks. A branch ref MUST never become visible with an old watermark or stale metadata.

After a crash before publication, unreachable staged objects MAY be pruned. After publication, all
objects referenced by the transaction MUST be durable. After a restart, the engine MUST validate a
namespace before its first use, and MUST rebuild it if its metadata, mappings or refs are
inconsistent. Opening a repository MUST NOT depend on the number of namespaces it holds. The engine
MAY remember that a pair of mapping roots is valid, because a root names its whole content. It MUST
forget it when any later read, including a tag read, meets damage.

#### Scenario: crash during publication

- **GIVEN** a process crashes after staging a new branch but before committing refs
- **WHEN** the repository restarts
- **THEN** the old complete transaction remains served, or the new complete transaction is rebuilt,
  and no mixed branch/metadata state is advertised

#### Scenario: damaged namespace after a restart

- **GIVEN** a repository with several namespaces, one of which has a damaged mapping
- **WHEN** the gateway restarts and a caller reads another namespace
- **THEN** that read does not wait for the damaged namespace or change it
- **WHEN** a caller then reads the damaged namespace
- **THEN** it is rebuilt from `main.git` before anything is served

### Requirement: MainRepository synchronization

`MainRepository` SHALL obtain fresh remote branch heads with a bounded GitHub operation, fetch only
missing objects under the repository fetch lock, verify every expected OID is present, enforce the
default-branch and branch-count ceilings, prune deleted branches and publish a validated snapshot.
Webhooks MAY accelerate synchronization but MUST NOT replace a request-time head check.

#### Scenario: webhook is stale

- **GIVEN** a webhook reports head H1 while GitHub is at H2
- **WHEN** a freshness gate or push starts
- **THEN** the engine obtains H2, fetches its delta and uses H2 for authorization

### Requirement: Native maintenance and explicit budgets

The engine SHALL maintain `main.git` and `facets.git` independently with commit-graph split writes,
changed-path Bloom filters, MIDX, repack and grace-period prune. Readers MAY continue using old pack
files while a private replacement pack set is prepared. Pruning MUST retain objects reachable from
main branches, facet branches, metadata refs and active staging repositories.

Packing and merging SHALL run in bounded steps while readers and projections continue. Merged packs
MUST stay until every reader and projection that started before the merge has ended. Only the deletion
of loose objects that a pack also holds MUST exclude readers and projections, in bounded intervals.

There MUST be no Josh 32-pack ceiling. `MAX_HISTORY_COMMITS`, `MAX_RULE_BYTES`, `MAX_PERIODS`,
`MAX_REBUILD_WALL_TIME`, ancestry and memory limits MUST be explicit configuration. Exceeding a
budget SHALL produce a bounded failure or rebuild queue, never a wider view.

#### Scenario: corrupt graph

- **GIVEN** a commit graph or Bloom file is missing or corrupt
- **WHEN** projection runs
- **THEN** bounded object traversal is used, a fallback metric is emitted and visibility is unchanged

#### Scenario: backlog of a full rebuild

- **GIVEN** a rebuild left more loose objects than one maintenance command can pack in time
- **WHEN** maintenance runs while readers are active
- **THEN** the objects are packed step by step, their loose copies stay until no reader is active, and
  a step that fails keeps the result of the earlier ones

### Requirement: Deterministic filtered trees

`filter_tree(rule_id, tree_oid, path_prefix)` SHALL memoize by that tuple, traverse entries in
byte-name order, preserve visible blob OIDs and entry modes, apply ordinary rules to symlinks,
and preserve visible gitlinks only when already present. It MUST omit empty directories and MUST
never copy a blob that is absent from `main.git`. If the filtered entries equal the source tree,
the source tree OID SHALL be reused.

#### Scenario: hidden-only change

- **GIVEN** a main commit changes only a path outside the current period
- **WHEN** the facet projects the commit
- **THEN** no new facet commit is emitted and no hidden tree or blob becomes reachable

### Requirement: Symbolic links stay inside the facet

A projected tree SHALL hold a symbolic link only when the root `.permissions` of the same main
commit says `symlinks: intra-facet` and the link's whole chain resolves inside that projected tree
under the bounds of ADR-029. A link to a folder SHALL be held only when, in addition, the period
rule selects every possible path of that folder, whether it exists or not, and the folder holds only
regular files, none of them a policy file. Any other link MUST be omitted, without a trace of its
target. Kept links SHALL preserve mode `120000` and their blob OID. The policy is part of the
projection input: a commit that changes it, moves or deletes a hop, or narrows a hop's readers MUST
be projected even when no selected path changed. Replay SHALL keep masked links in main. Read APIs MUST follow a link
only inside the facet and answer for an unresolvable link as for a missing path. They MUST NOT list a
link to a folder, nor follow it: the folder is listed under its own path.

#### Scenario: target narrowed

- **GIVEN** a facet holds `dev/link`, which points to `docs/a.md`
- **WHEN** a main commit removes the facet's readers from `docs/`
- **THEN** the facet commit for that change holds neither `docs/a.md` nor `dev/link`

#### Scenario: linked folder partly hidden

- **GIVEN** a facet holds `dev/link`, which points to the folder `docs/`
- **WHEN** a main commit adds `docs/private/`, which the facet's readers cannot read
- **THEN** the facet commit for that change keeps the other files of `docs/`, no longer holds
  `dev/link`, and says nothing of `docs/private/`

### Requirement: Deterministic commit rewriting

Facet commits SHALL preserve author, committer, timestamps, timezone, message and encoding exactly,
while removing `gpgsig`. They MUST contain no main OID, filter hash or engine trailer. A normal
commit has the prior facet commit as its sole parent. Empty or hidden-only commits MAY be omitted
according to the deterministic mapping policy. Incremental projection and rebuild from root MUST
produce byte-identical commit objects and trees.

#### Scenario: stable rebuild

- **GIVEN** a main history is projected incrementally and then after deleting `facets.git`
- **WHEN** both projections reach the same head and periods
- **THEN** facet commits, trees, metadata mappings and parent order are identical

### Requirement: DAG and merge projection

The engine SHALL project every upstream merge deterministically. It MUST resolve each parent through
`m2f`, remove null, duplicate and redundant ancestor parents while preserving remaining order, filter
the merge tree, omit an empty redundant merge and preserve metadata of an emitted merge. A missing
fork mapping MUST cause bounded recovery or a rebuild. First-parent traversal MAY be used for period
history, but MUST NOT replace content-DAG projection.

#### Scenario: merge with hidden second parent

- **GIVEN** a merge has visible first-parent content and a hidden second-parent-only change
- **WHEN** it is projected
- **THEN** the result has only the non-redundant visible parent topology and no hidden object

### Requirement: Semantic checkpoint reuse

An incremental checkpoint MAY be reused only when its upstream is an ancestor of the target, its
period blob is valid and hash-correct, rules are semantically equal through the checkpoint, no revoke
or retained move has an effective boundary before the checkpoint, and all required commits exist in
`main.git`. Revocation, retained moves, force-updates, malformed metadata, unresolved merges or
untrusted restores MUST force a root or earliest-safe rebuild.

#### Scenario: grant after checkpoint

- **GIVEN** a grant changes the current filter after checkpoint L but exposes no earlier history
- **WHEN** semantic validity through L is proven
- **THEN** the checkpoint is reused and history before the grant remains absent

### Requirement: Six event classes and V1 fan-out

The engine SHALL classify normal content, `GRANT`, `REVOKE`, retained `moves_at`, person directory
addition/removal and OIDC account reassignment events. A revoke invalidates affected namespaces
before rebuilding. An identity removal or reassignment removes its active binding before the next
read. V1 SHALL update every impacted filter at write time, with bounded parallelism, while doing no
projection work for unaffected filters. Single-flight keyed by repository, filter and target MUST
coalesce duplicate builds. K=1, 10, 100 and 500 MUST be measured.

#### Scenario: common-folder grant

- **GIVEN** one path is granted to 500 active facets
- **WHEN** the write is accepted
- **THEN** all 500 impacted facets are selected in V1, unaffected facets do no Git projection work,
  and the benchmark records fan-out latency and queue depth

### Requirement: Freshness Gate

Before exposing any facet ref, the gateway MUST authenticate and resolve tenant, obtain the latest
remote branch head, fetch and verify it in `main.git`, load `.org` and `.permissions` at that head,
resolve the stable identity, compile periods, and validate namespace metadata and mappings.
A raw filter hash match MUST NOT bypass identity-binding or semantic checks. A grant may update first.
A revoke, retained move, invalid state, missing identity, rebound identity or malformed metadata MUST
never serve stale content. An empty valid facet retains its watermark and returns an empty/no-access
answer rather than an old tip.

#### Scenario: revoke during advertisement

- **GIVEN** a caller is advertised before a direct upstream revoke
- **WHEN** the caller posts upload-pack after the revoke
- **THEN** the gate obtains the new head, blocks the old namespace and sends no revoked object

### Requirement: Local Git read protocol and triple barrier

The gateway SHALL serve `git-upload-pack` from `facets.git` with `GIT_NAMESPACE=facets/<filter_hash>`
and an explicit minimal environment. `uploadpack.allowAnySHA1InWant`,
`allowReachableSHA1InWant` and `allowTipSHA1InWant` MUST be false. Every want MUST equal an exact
advertised or freshly recomputed authorized tip for the current identity, branch and head.
Namespace scoping, upload-pack hardening and gateway want validation are independent barriers.
Shallow and partial clone negotiation MUST remain within that namespace, or be refused with a fixed
error when unsupported. Responses MUST be streamed with `Cache-Control: no-store, private`.

#### Scenario: hidden OID attempts

- **GIVEN** a caller knows a hidden commit, tree, blob, abbreviated OID or reachable hidden ancestor
- **WHEN** the caller requests each through full, shallow, partial or multi-want upload-pack
- **THEN** every request is refused and no hidden object is transmitted

### Requirement: Push replay and CAS

The push path SHALL preserve admission, body, pack, ACL, same-reader, linear-history, branch and
refusal guarantees. After acquiring the per-repository FIFO lock, it MUST perform an uncached remote
head check, fetch exact H, load rules and identity at H, and compare `cmd.old` with the caller facet
tip at H. It SHALL replay accepted commits onto full main tree H, write exactly once with
`--force-with-lease=refs/heads/<branch>:<H>`, read back with a bounded budget and publish native refs
atomically. A pre-unlock revocation fence MUST prevent a stale authorization from reaching CAS.

#### Scenario: invisible main advance

- **GIVEN** main advances with only hidden content after the caller facet tip V
- **WHEN** the caller pushes with `cmd.old == V`
- **THEN** the push is accepted if rules at H still authorize it, hidden H content is retained and
  deterministic replay may produce `cmd.new` as the pusher facet tip

### Requirement: Pusher invariant and read-back

Every accepted ordinary push whose commits already declare the pusher's recorded identity MUST satisfy
`pusher_facet_tip == cmd.new`. Otherwise the pusher facet tip MUST be `cmd.new` with only the author and
committer replaced (`controle-push` capability, "Author and committer set by the gateway"). If the pushed commit changes
the pusher's own rights and deterministic projection necessarily changes its tip, the upstream write
MAY succeed with fixed `VIEW_DIFFERS` warning and the new namespace is published. A CAS refusal,
read-back uncertainty or post-CAS race MUST never be reported as success without proof and MUST NOT
relay upstream text or credentials.

#### Scenario: rights self-modification

- **GIVEN** an accepted push changes the caller's own readable paths
- **WHEN** projection gives a different facet commit ID
- **THEN** the gateway reports fixed `VIEW_DIFFERS`, publishes the valid new facet and exposes no
  unfiltered commit

### Requirement: Recovery and deletion of facets.git

If `facets.git` is missing, corrupt or restored from an untrusted snapshot, the gateway MUST refuse
facet reads with bounded `503 Retry-After`, validate `main.git`, rebuild from root and publish a
complete transaction before serving. Recovery MUST preserve ACL semantics and deterministic OIDs.

#### Scenario: deleted facet repository

- **GIVEN** an operator deletes `facets.git` while `main.git` remains intact
- **WHEN** a caller reads after restart
- **THEN** the gateway rebuilds from `main.git`, serves only after metadata validation and never
  falls back to the deleted repository's stale refs

### Requirement: Web and MCP cut-over boundary

This change wave SHALL leave the web repository-content and MCP reader cut-over in §6.6 deferred.
The gateway Git path MUST be native now. The immediate follow-up wave SHALL route server-side content
reads through an authenticated Facet API with the same freshness gate and caller ACL, and SHALL remove
GitHub repository-content reads from those paths.

#### Scenario: deferred reader work

- **GIVEN** the native Git gateway wave is deployed
- **WHEN** implementation scope is reviewed
- **THEN** web and MCP reader migration is tracked as the immediate follow-up and is not silently
  treated as complete

### Requirement: Objective test and release gates

The engine test suite SHALL generate deterministic ACL histories with grants, revokes, retained
moves, merges, directory changes, OIDC reassignment, hidden-only commits, symlink/gitlink attempts
and empty facets. It MUST compare incremental projection, from-scratch rebuild and Josh-oracle trees,
including OIDs, metadata, parent order, visible blobs and absence of hidden reachability.

The 500-facet Git-only benchmark MUST generate 400–500 persons and active facets, measure cold and
warm K=1/10/100/500 fan-out, p50/p95/p99 latency, throughput, RSS, CPU, repository bytes, graph and
pack counts and queue depth. A live `run-facet-live-github.sh` suite MUST exercise a real GitHub
`identity-dev` repository. Release requires zero authorization leaks in 100,000 randomized attempts,
100% OID/tree equality, accepted-push invariant, no false acceptance after revoke, bounded queues,
disk below 60% during repack and a documented launch SLO decision for K=500.

#### Scenario: three-way gate

- **GIVEN** a seeded history and a 500-facet benchmark run
- **WHEN** the release gate executes
- **THEN** incremental, rebuild and oracle outputs are equal, all security attempts fail closed,
  resource metrics are recorded and the Go/No-Go decision is versioned
