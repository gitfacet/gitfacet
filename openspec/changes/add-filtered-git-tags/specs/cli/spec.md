# Spec Delta

## ADDED Requirements

### Requirement: List visible tags
`gfct tag list` SHALL print the tags advertised by `origin` to the signed-in person, with their commit and kind, and MUST NOT change the local repository. `--json` SHALL print one object with `version` and `tags`, each with `name`, `oid`, `target_oid` and `annotated`. A failed listing MUST exit with an error and never print an empty list.

#### Scenario: machine-readable list
- **WHEN** bob runs `gfct tag list --json` in a clone whose origin has a visible annotated tag `v1`
- **THEN** the output lists `v1` with its tag object id and its commit id, and `git tag --list` is unchanged
