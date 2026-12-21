# Spec Delta

## ADDED Requirements

### Requirement: Native pull request commands
The CLI SHALL expose `gfct pr create`, `list` with search, `view`, `diff`, `comment` including inline feedback, `review`, `checks`, `close` and `merge` with an explicit strategy. Commands SHALL use the GitFacet profile for the selected repository origin, support machine-readable JSON and use repository-local PR numbers. They MUST NOT require GitHub credentials, forward credentials across origins or implicitly push local work.

#### Scenario: Open and review a published branch
- **WHEN** a signed-in contributor creates a PR from a published branch and a reader submits an inline comment
- **THEN** the Web and CLI show the same number, revision, diff and feedback and the local checkout is unchanged

#### Scenario: Hidden PR
- **WHEN** a reader asks for a hidden or nonexistent PR by number
- **THEN** both commands yield the same nonzero exit, public error and JSON shape without hidden metadata

#### Scenario: Uncertain merge
- **WHEN** the server reports an uncertain outcome or the connection is lost during submission
- **THEN** the CLI reports uncertainty, exits nonzero and advises checking the request without automatically submitting another merge
