# Delta: banc-e2e

## Purpose

Move the hermetic and live gates to native FacetEngine Git operations while retaining Josh as an
oracle only.

### Requirement: Native Git-only gates

The suite SHALL run clone, fetch, ls-remote and push against the native gateway and MUST include the
three-way property suite, 500-facet deterministic benchmark, triple-barrier security tests, repack,
crash and deleted-facets recovery. `run-facet-live-github.sh` SHALL test a real GitHub
`identity-dev` repository. Josh MUST never serve a client protocol request.

#### Scenario: oracle comparison
- **WHEN** a seeded repository is projected incrementally and from scratch
- **THEN** both native results equal each other and the Josh oracle tree-by-tree
