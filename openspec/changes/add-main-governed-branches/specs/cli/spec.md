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
`gfct sync` SHALL synchronize the checked-out tracked branch under the current `main` policy and expose the Foundation 1 JSON contract, including a stable deleted-remote outcome.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> `gfct sync` SHALL use the checked-out branch's configured merge ref and matching origin tracking ref. It MUST preserve pre-fetch evidence and quarantine uncertain local history. A deleted remote branch returns the machine-readable `remote_deleted` outcome with exit code `0`, `transition: null`, `replayed: 0`, `quarantine_ref: null`, `action: "remote_deleted"`, and no branch recreation. The `--json` object retains the Foundation 1 fields `version`, `status`, `exit`, `transition`, `old_remote`, `new_remote`, `replayed`, `quarantine_ref`, `action` and `purge`; `remote_deleted` is the explicit additional success status and does not change any existing status or exit mapping.

#### Scenario: tracked feature branch after main rewrite
- **GIVEN** the checkout tracks `feature/x`, and a revoke rewrites both `origin/main` and `origin/feature/x`
- **WHEN** the user runs `gfct sync --json`
- **THEN** the command uses the new main-governed branch tip, replays only proven visible local commits, or returns a quarantine result without losing old commits

#### Scenario: tracked branch deleted remotely
- **GIVEN** `origin/feature/x` was deleted after the last sync
- **WHEN** the user runs `gfct sync --json`
- **THEN** the result has `status: "remote_deleted"`, `exit: 0`, `transition: null`, `replayed: 0`, `quarantine_ref: null`, and `action: "remote_deleted"`, local evidence is retained and no branch is recreated
