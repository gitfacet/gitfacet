# Delta: vue-filtree

## Purpose

Replace runtime Josh views with native materialized facets while preserving every ACL, branch,
history, empty-view, refusal and hidden-object guarantee in the canonical capability.

### Requirement: Native namespace and freshness

The gateway SHALL resolve the caller and current branch head, run the Freshness Gate, then serve
`facets.git` with `GIT_NAMESPACE=facets/<filter_hash>`. It MUST use exact tip wants and the three
independent namespace, upload-pack and gateway barriers. Runtime Josh URLs and `JOSH_*` variables
are removed. Josh is test-oracle only.

#### Scenario: stale facet
- **GIVEN** a revoke lands after advertisement
- **WHEN** the pack request arrives
- **THEN** the old namespace is never served and no revoked object is sent
