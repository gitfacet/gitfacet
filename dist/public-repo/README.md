# Open-Source Export to `gitfacet/gitfacet-server`

This directory holds files that live only in the public repository: its workflows, review
rules, license, and README. Everything else in the public repository (server, `gfct` CLI,
Docker image) is copied from this repository by `dist/assemble-public.sh`.

This file is an internal note and is not exported. The public repository's README is
`README.public.md`.

## 1. Overview

> **Suspended since 2026-12-16 (owner decision).** `cd-public-pr` and `cd-public-verify` run only
> when started by hand (`workflow_dispatch`); nothing is pushed to the public repository
> automatically, which stays at its last merged sync. To resume, restore their `workflow_run` and
> `schedule` triggers (kept as comments in each file) and the check in
> `tests/ci/verify-dist-and-workflows.sh`. The `public-export` CI task still verifies the export.

1. A merge to `main` here triggers the normal delivery chain (`cd-e2e-live` directly after `ci`).
2. After that succeeds, `cd-public-pr` assembles the export, verifies it completely, pushes
   the `sync/oss-main` branch to the public repo, and opens (or updates) a pull request.
3. **A human reviews and merges** that pull request into `main` on the public repo. No
   automation can do this on their behalf.
4. Merging triggers `publish.yml` on the public side: checks, multi-arch build (amd64 + arm64),
   publish to GHCR (`ghcr.io/gitfacet/gitfacet-server`) and Docker Hub, signed provenance
   attestation, then anonymous pull to verify the image is public and boots cleanly.
5. Here, `cd-public-verify` checks daily that the public repo and published image still match
   the open-source code on `main`.

A pull request is opened only when the open-source code changed. A commit touching only the
site, infra, or internal docs does not open one.

## 2. What is exported, what never is

**Exported** (allowlist, Git-tracked files only):

- `server/crates/{acl,core,gateway,facet-engine}` and the five OSS modules: `identity-dev`,
  `identity-oidc`, `tenant-single`, `upstream-github`, `upstream-local-git`;
- `cli/` and the two helper scripts needed by its tests;
- packaging: `Dockerfile`, `entrypoint.sh`, `docker-compose.yml`, `railway.toml`,
  `git-acl.example.env`, `versions.env`, `.dockerignore`;
- `LICENSE` (MIT), `README.md`, `SECURITY.md`, `deny.toml`, `.trivyignore`,
  `PUBLIC_MANIFEST.json`.

**Never exported**: `server/modules/tenant-saas`,
`server/crates/saas`, `dist/Dockerfile.saas`, `dist/saas`, `web/`, `infra/`, `docs/security/`,
`docs/design/`, `openspec/`, the generated distribution directory.

`server/Cargo.toml` and `server/Cargo.lock` are rewritten to drop the two private packages.
`tests/ci/verify-public-export.sh` rejects the export if any private path, package name,
symbol, secret name, or token remains.

`PUBLIC_MANIFEST.json` carries `oss_tree_sha256`, the hash of the entire exported tree
(content and executable bit of every file, excluding `.github/`). This determines whether the
OSS code changed. The public repo recomputes it on every run: a pull request modifying code
outside the sync flow fails the `manifest` check.

## 3. Files

| File | Role |
| --- | --- |
| `dist/assemble-public.sh [--with-governance] [DIR]` | Assembles the export. `--with-governance` adds `.github/` (initial commit of public repo only). |
| `dist/public-repo/.github/workflows/ci.yml` | Public repo CI: runs on untrusted PR code, holds no secrets. |
| `dist/public-repo/.github/workflows/publish.yml` | Image publishing: runs only on `main` and `vX.Y.Z` tags in the public repo. |
| `dist/public-repo/.github/{CODEOWNERS,dependabot.yml}` | Required reviewers; automated GitHub Actions updates. |
| `tests/ci/verify-public-export.sh DIR` | Exit gate: audits both public workflows, private content, Rust, image, scans. |
| `tests/ci/verify-public-sync.sh` | Sync status check (section 7). |
| `tests/ci/test-public-sync.sh` | Tests for the above against local mock servers. |
| `.github/workflows/cd-public-pr.yml` | Opens or updates the sync pull request. |
| `.github/workflows/cd-public-verify.yml` | Daily verification. |
| `.github/workflows/ci.yml`, `public-export` step | Replays assembly and all checks on every PR here. |

## 4. Threats and mitigations

A "pwn request" is an external pull request that tricks a workflow holding secrets or write
permissions into executing untrusted code. A lateral attack pivots from a compromised component
(an action, a token, a fork) toward publishing.

| Threat | Mitigation |
| --- | --- |
| External PR executes code with secrets | Public repo uses neither `pull_request_target` nor `workflow_run`. `ci.yml` only triggers on `pull_request` and `push`, with no secrets, no environment, and `contents: read` at most. |
| PR edits a workflow to steal a secret | The only secret (`DOCKERHUB_TOKEN`) lives in the protected `release` environment, issued only on `main` and `v*`. `publish.yml` never triggers on pull requests. |
| Publish from a fork or another branch | Every job in `publish.yml` requires `gitfacet/gitfacet-server` and `main` or a `v*` tag. A tag's commit must already be an ancestor of `main`. |
| Sync token is stolen | It cannot modify workflows (no `Workflows` permission: GitHub rejects the push), cannot push to `main` (protected branch), and cannot approve its own PR. Scoped solely to the public repo. |
| Sync slips in a `.github/` change | Export omits `.github/`; `cd-public-pr` refuses to push if the diff touches `.github/`, then rechecks the PR file list; `CODEOWNERS` enforces maintainer review. |
| Private code leaks into export | Allowlist during assembly, plus `verify-public-export.sh` before touching the sync token. Also runs on every PR here. |
| Private repo code executed during sync steals the token | The job holding `PUBLIC_SYNC_TOKEN` never checks out this repo and executes none of its scripts: it downloads a tarball, verifies its hash, and pushes. |
| Third-party GitHub Action is compromised | All actions are pinned by 40-char commit SHA. Checkout never persists credentials. Publish job uses no cache. |
| Cache poisoned by a PR contaminates the image | `publish.yml` builds with `no-cache: true`. |
| Code modified directly on the public repo | `manifest` check fails; `main` is protected; daily check reports `DRIFT`. |
| Published image does not match reviewed code | `org.opencontainers.image.revision` label compared against `main` HEAD; signed provenance attestation verifiable via `gh attestation verify`; daily check reports `IMAGE_STALE`. |
| Published image remains private | `verify-published` pulls anonymously; failure fails the release. |

## 5. One-time bootstrap

To be run by an owner of the `gitfacet` organization, in this order:

1. **Create the repo** `gitfacet/gitfacet-server`, public, empty (no README or license).
2. **Create the team** `@gitfacet/maintainers` with write access (`CODEOWNERS` names it as
   required reviewer).
3. **Initial commit**, from an up-to-date checkout of `main` in this repository:
   ```sh
   dist/assemble-public.sh --with-governance /tmp/gitfacet-server
   bash tests/ci/verify-public-export.sh /tmp/gitfacet-server
   cd /tmp/gitfacet-server && git init -b main && git add -A
   git commit -m "Initial export" && git remote add origin git@github.com:gitfacet/gitfacet-server.git
   git push -u origin main
   ```
   This is the only time `.github/` is pushed this way. Thereafter, any update to public
   workflows goes through a manual PR on the public repo from `dist/public-repo/.github/`.
4. **`release` environment** (Settings -> Environments): allowed branches/tags limited to
   `main` and `v*`; required reviewers if a second approval is desired; do not allow admins to
   bypass.
5. **Secrets and variables in `release` environment** (not repo-level): section 6.
6. **`main` branch protection** (Settings -> Rules):
   - pull request required, branch up to date with `main` before merging;
   - zero required approvals and no Code Owners review for now (a single maintainer merges);
     restoring one required approval is tracked in `gitfacet/gitfacet` issue #100;
   - required checks: all six jobs of `ci.yml` (`manifest`, `server`, `cli`, `security-rust`,
     `security-config`, `docker-build-and-scan`);
   - no direct push, no force push, no deletion, no bypass (including admins).
7. **`v*` tag protection**: creation restricted to maintainers, no modification or deletion.
8. **Actions settings** (Settings -> Actions -> General): default token read-only; require
   approval for all outside collaborators; forbid Actions from creating or approving PRs.
9. **First publish**: manually trigger `publish` on `main` (or merge a first PR). Then, once,
   make the GHCR package public (package page -> Package settings -> Change visibility) and
   link it to the repo. Until then, `verify-published` fails by design.
10. **Private side**: create `PUBLIC_SYNC_TOKEN` (section 6), then manually run
    `cd-public-verify` with "Fail if public repo does not exist yet" checked.

## 6. Secrets and variables

No secret is ever written in code. Everything is configured in GitHub.

**Public repo, `release` environment only**

| Name | Type | Contents |
| --- | --- | --- |
| `DOCKERHUB_TOKEN` | secret | Docker Hub access token scoped to write on the image repository. |
| `DOCKERHUB_USERNAME` | variable | Docker Hub account owning the token. |
| `DOCKERHUB_REPO` | variable | Image repository, in `account/gitfacet-server` form. |

If any of the three is missing, only GHCR publishing runs. GHCR needs no secret: the
workflow's ephemeral `GITHUB_TOKEN` suffices.

**Private repo**

| Name | Type | Contents |
| --- | --- | --- |
| `PUBLIC_SYNC_TOKEN` | secret in `public-sync` environment | Fine-grained token scoped solely to `gitfacet/gitfacet-server`: `Contents: write`, `Pull requests: write`, **no** `Workflows`, nothing else. |
| `PUBLIC_DOCKERHUB_REPO` | variable (optional) | Same value as `DOCKERHUB_REPO`: enables daily Docker Hub verification. |

About `PUBLIC_SYNC_TOKEN`:

- it must belong to a service account (or GitHub App) distinct from maintainers: a PR author
  cannot approve their own PR, guaranteeing human review;
- the `public-sync` environment in this repo must be restricted to `main`;
- set an expiration date and rotate it;
- without it, `cd-public-pr` logs that sync is skipped and succeeds.

## 7. Sync status states

`tests/ci/verify-public-sync.sh` ends with a line `PUBLIC_SYNC_STATUS=<state>`.

| State | Meaning | Result |
| --- | --- | --- |
| `IN_SYNC` | Public `main` and published image match current OSS code. | pass |
| `PR_OPEN` | An up-to-date sync PR is awaiting merge. | fail; pass with `--allow-pending-pr` |
| `DRIFT` | Public `main` differs from OSS code, with no up-to-date sync PR. | fail |
| `IMAGE_STALE` | Public `main` is up to date, but the image is not from its HEAD or is not public. | fail |
| `NOT_BOOTSTRAPPED` | Public repo does not exist yet, or is not public. | pass; fail with `--require-bootstrapped` |

`cd-public-pr` tolerates `PR_OPEN` (normal right after opening the PR). Daily `cd-public-verify`
is strict: a PR left open from the previous day fails it as a reminder.

`IMAGE_STALE` also appears while a release is building (1–2 hours after merge due to emulated
ARM builds). Re-run the check once publishing finishes.

## 8. Local commands

```sh
dist/assemble-public.sh /tmp/export                # assemble
bash tests/ci/verify-public-export.sh /tmp/export  # full check (cargo and docker required)
bash tests/ci/test-public-sync.sh                  # tests for the sync verifier
bash tests/ci/verify-public-sync.sh                # live read-only status
```

## 9. Known limitations

- **External contributions.** A PR opened on the public repo modifying code fails the
  `manifest` check. Changes must be ported here and come back via sync. Only `.github/`
  changes can be merged directly.
- **Public workflows.** They are not synced automatically (the token lacks permission). Any
  edit to `dist/public-repo/.github/` must be mirrored manually to the public repo; Dependabot
  action updates made there should be mirrored back here.
- **`Cargo.lock`.** Filtered without invoking `cargo`. If filtering ever goes wrong,
  `cargo --locked` fails in `verify-public-export.sh` before any publication.
