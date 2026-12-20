# Spec Delta

## MODIFIED Requirements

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

#### Scenario: two branches share a projected source commit
- **GIVEN** `main` and `feature/x` contain the same source commit under one main policy snapshot
- **WHEN** both facets are materialized
- **THEN** the source commit maps to the identical facet OID and each branch has an independent branch ref and watermark


### Requirement: MainRepository synchronization
`MainRepository` MUST fetch a bounded all-head snapshot with `--no-tags`, verify OIDs, prune deletions and retain one object store. It MUST retain up to `GITACL_MAX_BRANCHES` total heads (including the configured default head), publish no partial snapshot, and isolate a failed non-default branch from healthy heads and readiness.

#### Scenario: webhook is stale
- **GIVEN** a webhook reports head H1 while GitHub is at H2
- **WHEN** a freshness gate or push starts
- **THEN** the engine obtains H2, fetches its delta and uses H2 for authorization

#### Scenario: main rewrite moves all tracked heads
- **GIVEN** upstream rewrites `main` and updates `feature/x`
- **WHEN** the engine synchronizes
- **THEN** both new heads and their required ancestors are fetched under one lock before either is used for projection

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

#### Scenario: revoke invalidates every branch checkpoint
- **GIVEN** several branches have checkpoints under main policy H1 and H2 revokes a path
- **WHEN** the next projection runs
- **THEN** every affected checkpoint is fenced and rebuilt under H2 before serving


### Requirement: Freshness Gate
Before exposing a branch ref, the gateway MUST validate the caller, fresh `main` policy, branch head and facet metadata. Branch-local failures MUST be isolated.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> Before a branch ref is exposed, the caller, current `main` policy snapshot and requested branch head, branch metadata and namespace mappings MUST be fresh and valid. Every branch resolves the caller and all rights from the same verified `main` snapshot. A raw filter hash match MUST NOT bypass identity-binding or semantic checks. A grant may update first. A revoke, retained move, invalid state, missing identity, rebound identity or malformed metadata MUST never serve stale content. An empty valid facet retains its watermark and returns an empty/no-access answer rather than an old tip. A failure confined to a non-default branch hides only that branch and does not fail `/ready` or healthy `main` reads.

#### Scenario: revoke during advertisement
- **GIVEN** a caller is advertised before a direct upstream revoke on `main`
- **WHEN** the caller posts upload-pack for `feature/x` after the revoke
- **THEN** the gate obtains the new main head, blocks the old namespace and sends no revoked object

#### Scenario: revoke during branch advertisement
- **GIVEN** a branch was ready under main H1 and main advances to H2 with a revoke
- **WHEN** the caller requests `info/refs`
- **THEN** the H1 branch namespace is fenced and no revoked object or branch tip is advertised

### Requirement: Recovery and deletion of facets.git
Missing or corrupt facet storage MUST cause a bounded refusal and a complete root rebuild before serving. A branch without a visible anchor MUST be suspended.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> If `facets.git` is missing, corrupt or restored from an untrusted snapshot, the gateway MUST refuse facet reads with bounded `503 Retry-After`, validate `main.git`, rebuild from root and publish a complete transaction before serving. Recovery MUST preserve ACL semantics and deterministic OIDs. A corrupt or missing non-default branch namespace MUST receive the same bounded refusal while it is rebuilt from the shared root under the current `main` policy snapshot. A branch without a visible common anchor MUST be suspended and never given a synthetic base.

#### Scenario: deleted facet repository
- **GIVEN** an operator deletes `facets.git` while `main.git` remains intact
- **WHEN** a caller reads after restart
- **THEN** the gateway rebuilds from `main.git`, serves only after metadata validation and never falls back to the deleted repository's stale refs

#### Scenario: corrupt feature namespace
- **GIVEN** `feature/x` metadata or refs are corrupt while `main` and `feature/y` remain valid
- **WHEN** a caller reads the repository
- **THEN** reads of `feature/x` receive bounded `503 Retry-After` until a root rebuild publishes a complete transaction, while `main` and `feature/y` remain served

#### Scenario: no common visible anchor
- **GIVEN** a revoke rewrite removes every visible common ancestor of `feature/x` and `main`
- **WHEN** recovery runs
- **THEN** `feature/x` is suspended and no synthetic merge base or fallback history is published

