## MODIFIED Requirements

### Requirement: Namespaced facet refs and metadata
Each branch namespace and metadata transaction MUST be keyed by repository, facet key, main snapshot and branch. Tags and metadata stay private.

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
MainRepository MUST fetch a bounded all-head snapshot with `--no-tags`, verify OIDs, prune deletions and retain one object store. It MUST keep non-default heads.

#### Scenario: webhook is stale

- **GIVEN** a webhook reports head H1 while GitHub is at H2
- **WHEN** a freshness gate or push starts
- **THEN** the engine obtains H2, fetches its delta and uses H2 for authorization

#### Scenario: main rewrite moves all tracked heads
- **GIVEN** upstream rewrites `main` and updates `feature/x`
- **WHEN** the engine synchronizes
- **THEN** both new heads and their required ancestors are fetched under one lock before either is used for projection

### Requirement: Semantic checkpoint reuse
A checkpoint MUST be reused only after main snapshot, periods, mappings and every parent frontier are proven identical. Uncertainty fails closed.

#### Scenario: grant after checkpoint

- **GIVEN** a grant changes the current filter after checkpoint L but exposes no earlier history
- **WHEN** semantic validity through L is proven
- **THEN** the checkpoint is reused and history before the grant remains absent

#### Scenario: revoke invalidates every branch checkpoint
- **GIVEN** several branches have checkpoints under main policy H1 and H2 revokes a path
- **WHEN** the next projection runs
- **THEN** every affected checkpoint is fenced and rebuilt under H2 before serving

### Requirement: Freshness Gate
Before a branch ref is exposed, the caller, main and branch heads, main policy and branch metadata MUST be fresh and valid.

#### Scenario: revoke during advertisement

- **GIVEN** a caller is advertised before a direct upstream revoke
- **WHEN** the caller posts upload-pack after the revoke
- **THEN** the gate obtains the new head, blocks the old namespace and sends no revoked object

#### Scenario: revoke during branch advertisement
- **GIVEN** a branch was ready under main H1 and main advances to H2 with a revoke
- **WHEN** the caller requests `info/refs`
- **THEN** the H1 branch namespace is fenced and no revoked object or branch tip is advertised

### Requirement: Recovery and deletion of facets.git
A corrupt branch namespace MAY be rebuilt from main and the current policy. A branch without a visible anchor MUST be suspended and never given a synthetic base.

#### Scenario: deleted facet repository

- **GIVEN** an operator deletes `facets.git` while `main.git` remains intact
- **WHEN** a caller reads after restart
- **THEN** the gateway rebuilds from `main.git`, serves only after metadata validation and never
  falls back to the deleted repository's stale refs

#### Scenario: no common visible anchor
- **GIVEN** a revoke rewrite removes every visible common ancestor of `feature/x` and `main`
- **WHEN** recovery runs
- **THEN** `feature/x` is suspended and no synthetic merge base or fallback history is published

