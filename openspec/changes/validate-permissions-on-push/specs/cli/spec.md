# cli changes

### Requirement: Validate a repository tree
`gfct validate [PATH] [--read-compat] [--json]` SHALL inspect a Git worktree or plain directory with the shared ACL validator. Strict mode enforces push format rules. Read-compat mode accepts legacy policy syntax while still enforcing policy readability and cross-file safety.

#### Scenario: valid repository
- **GIVEN** a valid Git worktree or plain directory
- **WHEN** `gfct validate` runs
- **THEN** it exits 0 and prints a concise human report, or a JSON report with `valid: true`

#### Scenario: invalid repository
- **GIVEN** a repository with an invalid policy file
- **WHEN** `gfct validate` runs
- **THEN** it exits 1 and reports sorted issues, or emits JSON with `valid: false`

#### Scenario: Git and plain-directory collection
- **GIVEN** a Git worktree with ignored files and a plain directory with symlinks
- **WHEN** validation runs
- **THEN** Git collection excludes ignored files and plain collection does not follow symlinks
