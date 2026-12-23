# Spec Delta

## ADDED Requirements

### Requirement: Upstream tag inputs
The engine SHALL list upstream tags without fetching their targets, and fetch only the annotated tag objects needed for visible tags. Fetched tag objects MUST be kept under private refs of `main.git` and removed once the upstream no longer lists them. Facet repositories MUST contain no tag ref.

#### Scenario: tag on a commit outside every branch
- **GIVEN** an upstream tag points at a commit no branch reaches
- **WHEN** the engine synchronizes and lists tags
- **THEN** that commit is not fetched and the tag is not visible to anyone

### Requirement: Shared mappings across branches
Projecting an additional branch MUST keep the commit mappings already recorded for the same view, so a tag reachable only from `main` stays visible.

#### Scenario: second branch projected later
- **GIVEN** `v1` is visible through `main`
- **WHEN** `feature/x` is projected for the first time for the same view
- **THEN** `v1` is still visible with the same id
