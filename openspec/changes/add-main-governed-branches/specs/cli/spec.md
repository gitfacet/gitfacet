# Spec Delta

## MODIFIED Requirements

### Requirement: git configuration for the gateway only
The CLI SHALL isolate the Gateway credential helper and origin-scoped managed Git settings, including tracked non-default branches.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> Unless `--skip-git-config`, the CLI SHALL add to the global `git` configuration, for the gateway's origin only, an empty `helper =` line (which discards inherited helpers, such as the system keychain) followed by `helper = !'<path to gfct>' auth git-credential`.
>
> Unless `--skip-git-config`, the CLI SHALL also atomically write an owner-only (`0600`, inside `<config_dir>/git` mode `0700`) per-origin managed gitconfig file (`<sanitized-origin>-<16-hex-sha256>.gitconfig`) containing `pull.rebase = true` and `rebase.autoStash = true`, and register it idempotently in global `git` configuration under `includeIf.hasconfig:remote.*.url:<origin>/**.path`. Those settings MUST apply only to repositories with a remote under `<origin>/` and MUST NOT affect repositories hosted on other origins. The managed configuration MUST preserve the checkout's explicitly tracked branch and MUST NOT silently retarget a tracked non-default branch to `main`.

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
- **THEN** it synchronizes `feature/x` using that merge ref and matching origin tracking ref while using `main` only as the policy authority

## ADDED Requirements

### Requirement: Synchronize a tracked branch after a main-governed rewrite
`gfct sync` SHALL synchronize the checked-out tracked branch under the current `main` policy while preserving the closed Foundation 1 JSON outcome contract without distinguishing deleted, hidden and suspended remote branches.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> `gfct sync` SHALL use the checked-out branch's configured merge ref and matching origin tracking ref. It MUST preserve pre-fetch evidence and quarantine uncertain local history. When the tracked remote branch is absent from remote advertisement (whether deleted remotely, hidden by a revocation or suspended after a `main` rewrite), `gfct sync` MUST NOT silently claim deletion with exit `0` or recreate the ref; it MUST return the existing Foundation 1 `access_unavailable` outcome (`exit: 6`, `action: "check_access"`) while leaving the local branch, working tree and local evidence intact. The `--json` contract strictly preserves Foundation 1's closed set of statuses, exit codes and actions.

#### Scenario: tracked feature branch after main rewrite
- **GIVEN** the checkout tracks `feature/x`, and a revoke rewrites both `origin/main` and `origin/feature/x`
- **WHEN** the user runs `gfct sync --json`
- **THEN** the command uses the new main-governed branch tip, replays only proven visible local commits, or returns a quarantine result without losing old commits

#### Scenario: tracked branch absent, hidden or suspended remotely
- **GIVEN** `origin/feature/x` is no longer advertised after the last sync (deleted, hidden by revoke, or suspended)
- **WHEN** the user runs `gfct sync --json`
- **THEN** the result uses the closed Foundation 1 contract with `status: "access_unavailable"`, `exit: 6`, and `action: "check_access"`, local commits and evidence remain intact, and no remote branch is recreated
