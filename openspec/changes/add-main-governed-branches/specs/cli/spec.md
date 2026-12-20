## MODIFIED Requirements

### Requirement: git configuration for the gateway only
Managed Git configuration MAY keep rebase settings for a Gateway origin. It SHALL preserve an explicit tracked branch and MUST NOT silently retarget a non-default branch to `main`.

#### Scenario: clone after sign-in
- **GIVEN** alice has run `gfct auth login --url https://git.acme.test`
- **WHEN** she runs `git clone https://git.acme.test/acme/company-brain.git`
- **THEN** `git` obtains the token through `gfct` without asking her anything, and the clone succeeds with her permissions

#### Scenario: domain-scoped pull.rebase and rebase.autoStash
- **GIVEN** alice has run `gfct auth login --url https://git.acme.test`
- **WHEN** she checks `git config --get pull.rebase` and `git config --get rebase.autoStash` in a repository whose remote is `https://git.acme.test/acme/company-brain.git`, and in another repository whose remote is `https://github.com/acme/company-brain.git`
- **THEN** both settings evaluate to `true` in the `git.acme.test` repository and remain unset in the `github.com` repository

#### Scenario: feature branch tracking remains selected
- **GIVEN** a repository tracks `refs/heads/feature/x` at the Gateway origin
- **WHEN** `gfct sync` runs
- **THEN** it synchronizes `feature/x` while using main only as the policy authority

## ADDED Requirements

### Requirement: Synchronize a tracked branch after a main-governed rewrite
`gfct sync` SHALL use the checked-out branch's configured merge ref and matching origin tracking ref. It MUST preserve pre-fetch evidence and quarantine uncertain local history. A deleted remote branch returns stable JSON and is not recreated.

#### Scenario: tracked feature branch after main rewrite
- **GIVEN** the checkout tracks `feature/x`, and a revoke rewrites both `origin/main` and `origin/feature/x`
- **WHEN** the user runs `gfct sync --json`
- **THEN** the command uses the new main-governed branch tip, replays only proven visible local commits, or returns a quarantine result without losing old commits

#### Scenario: tracked branch deleted remotely
- **GIVEN** `origin/feature/x` was deleted after the last sync
- **WHEN** the user runs `gfct sync --json`
- **THEN** the result is `remote_deleted`, local evidence is retained and no branch is recreated
