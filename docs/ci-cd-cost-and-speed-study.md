# CI/CD cost and speed study

**2026-12-22 note.** This study records the pre-simplification pipeline. The former `cd-dist` and `cd-demo` references below are historical measurements. The current pipeline is documented in `docs/ci.md` and `infra/README.md`.

Date of the measurements: 2026-12-13. The repository is a private GitHub repository using
standard Linux runners unless a workflow variable selects another label. CI heavy jobs support amd64
and arm64 Linux self-hosted runners. Release packaging remains on an amd64 Linux runner selected
by `GITFACET_CD_AMD64_RUNNER`. Prices below are public
list-price estimates, excluding tax and support contracts. Provider prices and quotas change, so a
purchase decision must be rechecked against the provider's current price sheet and the region used
by the repository.

## Executive summary

The current two-core GitHub runner is CPU-bound during cold Rust and image builds. The longest
latency is created by the two-tenant image, the public export checks, and the load suite's timers.
The largest avoidable cost was loss of validated pull-request cache entries when a merge ran on
`main`. The `main` Plan imported a successful same-repository PR artifact, but the final `ci` job
removed those entries before `Save main result cache`. The resulting `turbo-v1-*` cache lacked
hashes from the current `main` head, which caused the 13–15 misses on docs-only PR #90 (`49166995768`).
Separately, PR #141 run `49172081364` confirmed that the single `restore-keys: turbo-v1-` step already
restored `main`'s newest cache (`turbo-v1-49168424912-1`), while its 17 misses were expected because
PR #141 modified `.github/workflows/ci.yml` (listed in `turbo.json` `globalDependencies`).

This branch keeps the normal single Turborepo restore, imports only on a `main` push, and promotes
entries when CI workflow/task-graph definitions did not change between `github.event.before` and
`github.sha`. Because every cached task except `sbom` declares `"outputs": []`, default promotion
explicitly adopts a widened trust model for this private repository (forks disabled, write-access
authors): it persists the pass/fail verdicts of **all 17 non-`published` tasks** (Rust tests/clippy,
E2E suites, image scans, public export, web, idp, workflow lint) into `main`'s cache for up to
14 days, while `plan-check.sh` validates `-meta.json`, `-manifest.json`, and decompressed `.tar.zst`
entries (`.turbo/turbo-*.log` regular files only, bounded size, no symlinks or workspace files) so
promoted entries cannot write workspace/artifact files on replay. `strict` limits PR imports to
the merge run so only post-merge `main` executions persist, while `false` disables import. The Rust cache steps now use the shared
`rust-server-cli` key, removing five duplicated `v0` cache families and allowing `cd-public-pr`
to hit the same Cargo cache. `cd-saas` checks the latest verified deployed-commit artifact marker
(`deployed-saas-production` when `PROD_INFRA_ENABLED=true`, else `deployed-saas-staging`) in O(1)
API calls before allocating image-build and deployment jobs. `cd-public-pr` restores Cargo
targets, seeds `VERIFY_PUBLIC_TARGET_DIR`, and builds its export image through BuildKit with a
read-only layer cache.
No external provider, long-lived credential, or deployment contract is changed.

## Measured baseline

### Runs inspected

| Run | Event and result | Wall-clock job durations | Finding |
|---|---|---:|---|
| `49166995768` | PR #90, `df21c376`, in progress at collection | Plan 13 s, AI review 100 s, `build-dist` 123 s, remaining shards active | 13 MISS and 4 HIT in Plan. Docs/OpenSpec-only changes still started every build-dependent shard. |
| `49165912886` | PR #90, `429c3245`, success | AI review 130 s, Plan 17 s, fast shard 65 s, final 20 s | Default-branch cache (`turbo-v1-*`) made only the fast shard run. |
| `49165304508` | PR #90, `5c1b6f8e`, success | AI review 78 s, Plan 10 s, fast shard 69 s, final 12 s | Default-branch cache (`turbo-v1-*`) was effective until `main` moved ahead and discarded PR-imported hashes. |
| `49164219744` | Code-changing PR, success | 2,915 s summed job time | Nine shard/build jobs. Wall-clock was approximately 13 minutes. |
| `49165999482` | `main` push, success | 650 s summed job time | Cold `build-dist` was 453 s. |
| `49165168766` | `cd-saas`, failure | 722 s summed job time, about 12 m 20 s | Build 518 s, staging deploy 189 s, then production head guard failed. |
| `49165969794` | `cd-public-pr`, success | 808 s in export verification, about 13 m 28 s | Export Rust checks, image build, and scans ran without restored Cargo or BuildKit cache. |
| `49165969781` | `cd-railway`, success | 232 s | Rebuilt and pushed the release image after the live chain. |
| `49165238857` | `cd-e2e-live`, success | 442 s | Release image endurance and live GitHub suite. |

The follow-up measurements for PR #145 are run `49201916488` and its merged `main` run
`49204092858`. The PR jobs took 8m22s in `build-dist`, 8m31s in `shard-public`, 7m55s in
`shard-e2e-host`, 6m35s in `shard-saas`, 6m24s in `shard-dist`, 4m53s in `shard-fast`, 4m17s in
`shard-load-2`, and 3m20s in `shard-load-1`. The merged run spent 9m28s in `build-dist` while the
only distribution miss was `sbom`, which completed in about one minute. Its `cd-dist` package took
33s before publish, `cd-e2e-live` spent 3m39s in the live job and failed the live gate, and the
successful `cd-saas` run spent 9m17s in its build plus 3m31s staging and production deployment
steps. The scope jobs for `cd-railway` and `cd-public-pr` correctly skipped after the failed live
gate.

The GitHub API cache inventory at collection contained 291 entries and 10,640,595,440 bytes,
which is 10.64 GB decimal or 9.91 GiB. BuildKit blobs occupied 4.97 GiB, the `v0` cache family
4.64 GiB, Node 0.15 GiB, and Turborepo result caches 0.017 GiB. This is at or above the stated
10 GB Actions cache allowance once API overhead and concurrent writes are considered. The many
BuildKit blob entries are the dominant churn source.

The repository documentation records a controlled profile on the same two-core class. A forced
server change took 26.1 minutes when image layers were cold and 15.9 minutes when layers were
cached. A fully cached run took 1.2 minutes. The one-task profile identified `e2e-load` at 453 s,
`e2e-core` at 360 s, `e2e-security` at 262 s, `e2e-phase0` at 193 s, and `public-export` at
95 s. Cold image builds were about 800 s for SaaS and 360 s for the public export.

### Build duplication map

| Workflow | Rust, Docker, or Next work | Reuse today | Cost consequence |
|---|---|---|---|
| `ci.yml` | `shard-fast` builds host Rust targets, `build-dist` assembles and builds `git-acl-dist:ci`, `shard-dist` and both load shards reuse that image artifact, `shard-saas` builds `dist/Dockerfile.saas`, and `shard-public` builds and checks the public export image plus Rust crates. | Shards share the distributable image through an artifact. BuildKit scopes are separate for distributable, SaaS, and public images (with an `-arm64` suffix on arm64 runners so arm64 CI builds do not overwrite the amd64 release cache). | A code-changing PR can allocate every image and Rust build even when a prior branch cache exists only on another ref. |
| `cd-dist.yml` | Assembles `dist/release`, builds a release image for smoke testing, and saves a verified image artifact. | Writes the `git-acl-dist` GHA BuildKit scope and uploads the distributable plus the two-file image artifact, `git-acl-release.tar.gz` and its one-line `.sha256`. | This is the only chained release-image build. |
| `cd-e2e-live.yml` | Downloads the `dist-release` and verified release-image artifacts, validates the one-line tarball checksum, loads the image, and separately compiles the `gfct` CLI. Manual dispatch retains the build fallback. | Verifies the image tarball SHA-256 before endurance and live tests. | The release image is tested exactly once after `cd-dist`. |
| `cd-railway.yml` | Downloads the tested release-image artifact, validates the one-line tarball checksum, loads it, and pushes the same bytes to the private GHCR repository. Manual dispatch retains the build fallback. | Reads the release artifact from the successful `cd-e2e-live` run and keeps the production environment and private-image assertion. | The post-test Docker rebuild is removed from the chained path. |
| `cd-saas.yml` | Looks up the newest verified deployed-commit artifact marker (`deployed-saas-production` / `deployed-saas-staging`), compares the full range to the triggering SHA, then builds the SaaS gateway and a staging Next image. The production job builds the Next image again because its Clerk public build argument is different. | Separate GHA BuildKit scopes for gateway and web. Images are pushed by tag and consumed by digest. | The 518 s SaaS build in run `49165168766` happens before production's stale-head refusal. |
| `cd-public-pr.yml` | Reassembles the public tree, runs all-features Rust checks, builds an export image, and scans it. | Before this branch, no Cargo cache and no prebuilt BuildKit image were supplied. This branch restores both read-only. | The export verification job took 808 s in run `49165969794`. |
| Public `publish.yml` | Rebuilds the public image for `linux/amd64` and `linux/arm64` with `no-cache: true`. | No cache is intentionally allowed in the public release job. | A verified private export is built again as a multi-arch public release. |

The safe architectural target is digest promotion. CI should publish the exact image digest it
tested, `cd-e2e-live` should test that digest, and Railway, SaaS, and public synchronization should
consume it. This is deferred to Tier 2 because registry permissions, provenance attestations, and
rollback records must be changed together.

### PR #90 root cause and PR #141 verification

PR #90 was documentation and OpenSpec only, and its head was behind `main`. `turbo.json` does not list
`docs/` or `openspec/` in task inputs, so those paths did not directly invalidate the tasks. The normal
`restore-keys: turbo-v1-` restore already finds the newest default-branch cache; pull-request refs do
not save `turbo-v1-*` entries.

The missing entries on PR #90 were discarded on the prior `main` merge run. In `main` run
`49168424912` (the merge of code PR #74), `plan` imported the successful pull-request `turbo-cache`
artifact and the four heavy shards therefore skipped work. The final `ci` job then dropped all imported
files before `Save main result cache`, so the saved `turbo-v1-49168424912-1` cache never contained
the validated hashes from `main`'s current head. Subsequent docs-only pushes on PR #90 restored that
incomplete `main` cache and had to re-run 13–15 tasks. Independently, live logs from PR #141 run
`49172081364` proved that the single `restore-keys: turbo-v1-` step already matched
`turbo-v1-49168424912-1` (its 17 misses were expected because PR #141 edited `.github/workflows/ci.yml`,
which is in `turbo.json` `globalDependencies`), making the earlier second restore step dead code.

The fix keeps only one restore in each of `plan` and `ci`, imports on a `main` push, requires
unchanged CI workflow/task-graph files between `github.event.before` and `github.sha`, and promotes
eligible entries via `plan-check.sh` (`stage-promoted` / `promote`). Under this widened trust model
(private repository with forks disabled and write-access authors), because all 17 non-`published`
tasks declare `"outputs": []`, promotion persists their pass/fail verdicts in `main`'s cache for up
to 14 days while validating `-meta.json`, `-manifest.json`, and decompressed `.tar.zst` contents
(log-only `.turbo/turbo-*.log` files, no symlinks or workspace/artifact files). Promotion retains
mtimes via `cp -p`/`copy2`, uses a one-day separate artifact, and skips existing files (`no-clobber`).
`GITFACET_CI_IMPORT_PR_CACHE=strict` limits imported entries to the single merge run (persisting
only post-merge `main` executions), while `false` disables the import.

The recorded Plan for PR #90 `df21c376` was 4 HIT and 13 MISS, selecting `build-dist`,
`shard-e2e-host`, `shard-saas`, `shard-public`, `shard-dist`, and both load shards. The aggregate
`ci` check remains required.

The release-image follow-up removes the main-only cold rebuild. `plan` now verifies a
same-repository PR image artifact when the merged commit's assembled distributable inputs match the
PR build (including PRs that changed `server/` or `dist/`). The artifact carries a deterministic
`DIST_INPUT_SHA256` over the selected heavy-runner label and the assembled files, excluding
`DIST_MANIFEST.txt`, so an arm64 build cannot be reused by an amd64 runner and squash merges do not
depend on a local PR ref. The merge
parent must be a valid commit and `.github/workflows/ci.yml`, `turbo.json`, `tests/ci/`, and
`dist/assemble.sh` must be unchanged across the merge. It is accepted only under the existing
`GITFACET_CI_IMPORT_PR_CACHE` trust switch and only after its SHA-256 sidecar passes. With that
image available, a main run with an `sbom` miss skips the 9m28s image build and still produces the
four required CycloneDX files from the loaded image. `strict` and `false` provide immediate
disable paths and a missing or mismatched artifact falls back to a normal build.

The `build-dist` cleanup now checks `df -BG --output=avail /` and removes hosted-runner directories
only below 14 GiB free. The measured PR #145 cleanup step took 1m42s, which is skipped on runners
already above that threshold.

The chained release image is saved once by `cd-dist`, checksum-verified before endurance and live
GitHub tests in `cd-e2e-live`, then checksum-verified again before the private GHCR push in
`cd-railway`. Manual dispatch retains its source build fallback. This preserves the existing
artifact retention, workflow-run guards, production environment, private-image assertion, and
rollback records while removing two Docker rebuilds from the trusted chain.

### `cd-saas` run `49165168766`

The run built the gateway and staging web image for 518 s, deployed staging for 189 s, and passed
smoke tests. `infra/scripts/assert-main-head.sh` then found that `main` had advanced from
`00fdc03d` to `1d4308f0` with non-release changes. The production job failed before its production
image build or apply. To prevent `workflow_run` from confusing a newer `main` head (`run.head_sha`)
with the triggering `ci` commit actually deployed (`needs.gate.outputs.sha`), `e2e-staging`
uploads `deployed-saas-staging` when `STAGING_E2E_ENABLED == 'true'` (or `smoke-staging` does
when `STAGING_E2E_ENABLED != 'true'`, so the marker is written only once staging can no longer
roll back) and `verify-production` uploads `deployed-saas-production` (exact `source_commit=<sha>`,
marked `continue-on-error: true` so transient Artifacts API hiccups never trigger rollback). The corrected `gate` performs an O(1) lookup via `actions/artifacts?name=...`
and verifies the producing run via `actions/runs/<id>` (`.path == ".github/workflows/cd-saas.yml"`,
`event == "workflow_run"`, `head_branch == "main"`, `conclusion == "success"`, same repository)
with zero N+1 `/jobs` scans, so long streaks of skipped docs merges cannot time out the gate or
push the last deployment out of scope. It then compares that verified deployed SHA with the
triggering SHA, checking status, ancestry, commit counts (`files | type == "array"`,
`commits | type == "array"`, `ahead_by == (commits | length)`, non-empty `files`), and both current
and previous names for renames against an explicit non-runtime skip list (`docs/*`, `openspec/*`,
`dist/release/*`, root markdown/license docs, and agent config dirs): any path outside that skip
list, or any missing/ambiguous API result, fails closed (`changed=true`). This preserves a pending
code deployment when a docs-only merge follows a failed production attempt and prevents future
runtime inputs from silently skipping deployment.

### `cd-public-pr` run `49165969794`

The export job spent 808 s in one verification job. `verify-public-export.sh` performs public
workflow audits, all-features Rust formatting, clippy and tests in an isolated target directory,
an image build, and Trivy configuration, filesystem-secret, vulnerability, and image-secret
scans. The workflow had no Cargo cache action and did not pass a prebuilt image to the verifier,
so both Cargo and the image build were cold. The workflow now restores the default-branch Cargo
cache, copies any restored `server/target/debug` and `cli/target/debug` into
`$RUNNER_TEMP/public-verify-target` using the same `flock` protection as CI, and passes that
directory as `VERIFY_PUBLIC_TARGET_DIR`. It also supplies an image built by the pinned BuildKit
action with a read-only `gha` layer cache. The verifier still performs every check.

## Cost and latency model

GitHub's private Linux standard rate used here is `$0.006` per runner minute after included
allowance. The model charges the sum of job minutes because parallel jobs consume parallel billed
minutes. It uses two scenarios.

- A code-changing PR runs the measured 2,915 s summed job time, or 48.6 runner minutes. AI review
  and setup bring the planning and aggregation overhead to approximately 55.7 runner minutes in
  the measured run with all nine task/build jobs.
- A docs-only PR after the cache fix runs Plan, AI review, and the aggregate job, estimated at
  3.0 runner minutes. No task shard or image build is planned.
- A changed main commit runs the measured 650 s CI sum plus the chained CD jobs. The observed
  chain adds about 24 runner minutes for `cd-saas`, `cd-e2e-live`, `cd-railway`, and `cd-public-pr`
  when those stages are enabled. The model uses 35 runner minutes for a cached release chain and
  60 minutes for a cold chain with public export and image builds.

The table assumes one main merge and CD chain per PR. It is a capacity model, not an invoice. If
only a fraction `p` of PRs changes runtime code, replace the per-PR CI term with
`p * 55.7 + (1-p) * 3.0` minutes and the CD term with `p * 35` to `p * 60` minutes.

| PRs/day | Code CI minutes/day | Docs-only optimized CI minutes/day | CD minutes/day, cached to cold | Estimated current monthly cost, 30 days |
|---:|---:|---:|---:|---:|
| 5 | 278.5 | 15.0 | 175 to 300 | `$81.7` to `$104.7` |
| 15 | 835.5 | 45.0 | 525 to 900 | `$245.1` to `$314.1` |
| 30 | 1,671.0 | 90.0 | 1,050 to 1,800 | `$490.2` to `$628.2` |

For an all-docs workload, Tier 0 reduces the CI part from 55.7 to about 3.0 minutes per PR and
removes the CD chain. At 15 PRs/day that is approximately 821 runner minutes saved per day, or
`$147.8` per 30 days at the stated rate. Runtime-heavy workloads remain dominated by the E2E
timers and image builds.

## Provider comparison

The figures are directional public list-price ranges for Linux x86 runners and managed build
services. CPU and NVMe performance varies by size and region. Every option must be tested with the
repository's Rust, Docker, and Next workloads before migration.

| Provider | Public pricing signal and performance | Cold start and cache | Security and migration fit |
|---|---|---|---|
| RunsOn | AWS-backed EC2 pricing plus RunsOn control-plane/license fee. Spot can approach `$0.003–$0.01` per 2 vCPU-minute before license and EBS. | EC2 launch commonly 30–120 s. EBS and S3 caches can persist cargo and BuildKit data. | GitHub App and OIDC model is workable. Spot interruption handling must be tested. Good fit when AWS and EU data locality matter. |
| Blacksmith | Public plans have included free quota and roughly `$0.008` per 4-vCPU-minute and `$0.016` per 8-vCPU-minute in the observed list. | Warm images and local NVMe are a strong fit for Rust and Docker. Cold start is commonly seconds to low tens of seconds. | Drop-in GitHub runner labels and OIDC support make migration small. Keep fork PR jobs on GitHub-hosted runners until isolation is verified. |
| Depot.dev | Remote builders and cache are commonly priced per build or compute minute. A planning range is `$0.01–$0.03` per vCPU-minute, with cache storage and registry charges separate. | Persistent NVMe and remote BuildKit cache reduce cold Docker builds. Builder startup is usually seconds. | Excellent Docker fit. It does not replace arbitrary shell runner capacity, so keep CI tests on GHA or another runner. Use OIDC and short-lived tokens. |
| Namespace.so | Public plans are capacity-based. A practical planning range is `$0.01–$0.03` per vCPU-minute plus storage. | Dedicated high-IOPS runners and reusable images can make Rust builds much faster. Startup depends on pool size. | Requires more runner and network policy work than a pure GitHub label. Validate fork isolation and audit logging. |
| WarpBuild | Public pricing is usage-based with high-CPU runners and cache services. Budget `$0.01–$0.03` per vCPU-minute until a quote is obtained. | Warm pools and NVMe are aimed at short startup and fast Docker layers. | GitHub Actions-compatible migration is plausible. Confirm OIDC, private PR behavior, and EU region availability. |
| BuildJet | Public GitHub runner pricing is typically below large GitHub-hosted runners, with 4–32 vCPU classes. Budget `$0.008–$0.02` per vCPU-minute. | Fast VM launch and local SSD are useful for Cargo. Cache support is compatible with Actions cache semantics. | Small workflow change. Confirm token isolation and whether fork PRs can run safely on the selected pool. |
| Hetzner Cloud with ephemeral ARC/JIT | CX instances are often about `$0.004–$0.01` per 2 vCPU-minute in EU, with low-cost volumes. ARC controller and egress add fixed cost. | VM creation is typically 20–60 s. Local NVMe is limited by instance type, so use a dedicated volume or remote cache. | Maximum control and low EU cost. The team owns ARC scale, patching, JIT token lifecycle, network egress, and fork isolation. |
| Scaleway with ephemeral ARC/JIT | DEV or PRO instances commonly plan around `$0.006–$0.02` per 2–4 vCPU-minute in EU, plus block storage. | EU launch is commonly tens of seconds. Local SSD and object storage options are useful. | Similar operational burden to Hetzner. Strong EU locality. Use GitHub JIT registration tokens and OIDC, never a static runner token. |
| Buildkite | Hosted agents and Buildkite control plane are commonly priced per agent minute plus infrastructure. Budget `$0.01–$0.03` per vCPU-minute before agent cost. | Elastic agents can use persistent volumes and image layers. | Strong pipeline control and secrets model, but this is a migration to a second CI system. Preserve GitHub required checks with a status bridge. |
| Cirrus Runners | Usage and machine pricing are provider-specific. Budget at cloud cost plus a control-plane margin. | Good matrix and VM support, but cache and GitHub status behavior need a proof of concept. | Relevant for specialized VMs. More migration effort than a GitHub-compatible runner label. |

### Cache and build strategy comparison

| Strategy | Quantitative implication | Recommendation |
|---|---|---|
| GitHub Actions cache | 10 GB repository allowance. Current inventory is 10.64 GB API bytes, dominated by 4.97 GiB BuildKit blobs. | Keep small Turborepo result entries. Reduce BuildKit scope churn and do not cache duplicate image variants. |
| `sccache` with Cloudflare R2 or S3 | R2 storage is about `$0.015/GB-month` with low or zero egress in the documented class. S3 Standard is about `$0.023/GB-month` plus request and egress fees. A 20 GB cache is under `$0.50/month` before requests. | High-value Tier 2 for Rust. Namespace keys by toolchain, target, lockfile, and trust boundary. Use OIDC or short-lived cloud credentials. Never let fork PRs write to a shared production cache. |
| GHCR BuildKit cache | Registry storage and transfer pricing apply. Image layers can be shared across jobs, but mutable tags and multi-arch manifests create churn. | Use immutable digest tags and one cache scope per image family. Promote the tested digest to CD. |
| Depot Registry or S3 BuildKit cache | External cache removes pressure from the 10 GB GHA quota and can offer persistent NVMe-backed reuse. | Best Tier 2 Docker option when Depot is selected. Keep a read-only cache for PRs and a write cache for trusted main. |
| Turborepo remote cache | Result objects are small compared with image blobs. A private remote cache adds a subscription or object-storage cost and token management. | Useful when CI runs on several providers. Keep task hashes and `plan-check.sh` as the source of truth. Separate read and write credentials for forks. |

## Recommended tiers

### Tier 0, free repository changes

1. Keep the normal single Turborepo restore and, under the explicit widened trust model (private
   repo, forks disabled, unchanged CI/task-graph definitions), persist pass/fail verdicts of all
   17 non-`published` tasks into `main`'s cache for up to 14 days while `plan-check.sh` verifies
   `outputs: []` and log-only `.tar.zst` payloads (preventing workspace/artifact writes on replay).
   `strict` limits persistence to post-merge `main` verdicts and `false` disables import.
2. Deduplicate Cargo target caching with `shared-key: rust-server-cli` across all five Rust
   shards in `ci.yml` (writing only from `shard-fast` on `refs/heads/main` when Rust compiles)
   and reuse that shared cache read-only in `cd-public-pr.yml` (`VERIFY_PUBLIC_TARGET_DIR`),
   eliminating 5× duplicated `v0` cache entries and speeding up public export checks.
3. Use the `cd-saas` O(1) verified deployed-commit artifact marker gate (`deployed-saas-production` /
   `deployed-saas-staging`). Documentation and OpenSpec-only pushes do not allocate image-build,
   staging, smoke, E2E, production, or rollback runners. The aggregate `ci` check remains intact.
4. Keep BuildKit cache scopes stable and read-only in `cd-public-pr` (and existing chained CD
   workflows), prune old entries, and monitor the cache API total weekly; cross-workflow immutable
   digest promotion across `cd-dist`/`cd-e2e-live`/`cd-railway`/`cd-saas` stays deferred to Tier 2.
5. Keep `ai-review` isolated exactly as it is. Its implementation is staged from the trusted base,
   the model process has a cleaned environment, and only the final publish step has pull-request
   write permission.

Expected result is zero provider cost, docs-only PR CI around 3 runner minutes, and no CD chain for
non-runtime main changes.

### Tier 1, drop-in runner

Blacksmith is the first provider to trial for this Rust plus Docker plus Next workload. Its observed
4-vCPU and 8-vCPU public price points are below the measured GitHub larger-runner estimate, while
warm images and local NVMe address the 800 s SaaS and 360 s export cold builds. A 4-vCPU trial is
about `$0.008/minute` in the observed list and a 8-vCPU trial about `$0.016/minute`. The measured
server-change run is expected to move from about 25 minutes of wall time to roughly 9–14 minutes,
while the load suite's timer floor remains. RunsOn is the second choice when AWS spot economics,
EBS, and S3 cache ownership are more important than the smallest migration.

Start with trusted main and same-repository PRs. Keep untrusted fork PRs on GitHub-hosted runners
until the provider demonstrates VM isolation, token scoping, network egress controls, and complete
OIDC support. Set `GITFACET_CI_HEAVY_RUNNER` in repository Actions variables to the provider's amd64 or arm64
Linux label. The value routes `build-dist`, `shard-fast`, `shard-e2e-host`, `shard-dist`,
`shard-load`, `shard-saas`, `shard-public`, and `cd-public-pr.prepare`. Set
`GITFACET_CD_AMD64_RUNNER` for the amd64-only `cd-dist.package` and `cd-e2e-live.live` jobs (existing installations using an amd64 `GITFACET_CI_HEAVY_RUNNER` should also set it to that amd64 label to stay off `ubuntu-latest`), or
leave it unset to use `ubuntu-latest`. `GITFACET_CI_RUNNER` remains a fallback for one-label
installations. `cd-railway.build`,
`cd-saas.build`, and `cd-saas.deploy-production` stay on `ubuntu-latest` because they carry a
deployment environment or `packages: write` privileges. Plan, aggregate, scope, publish, and sync
jobs stay on `ubuntu-latest`.
The measured PR #145 workload is expected to move from roughly 13 minutes wall-clock toward
9–14 minutes on a warm 4–8 vCPU runner. Reusing the verified PR image saves about 9m28s on the
main `sbom` path, and digest promotion removes up to two additional release-image builds.

### Tier 2, distributed cache and zero rebuild CD

Add `sccache` backed by R2 or S3 for Cargo and a persistent BuildKit cache in GHCR, Depot Registry,
or S3. Use a cache key that includes the Rust toolchain, target triple, lockfile hash, compiler
flags, and repository trust class. PRs get read-only access to a public or sanitized cache. Main
gets a separate write role through GitHub OIDC with a short-lived cloud session.

Publish the CI-tested gateway and web images by immutable digest. CD should promote those digests
and the tested distributable artifact instead of rebuilding Rust or Docker images in
`cd-saas`, `cd-railway`, and `cd-public-pr`. Production still keeps the main-head, staging-image,
health, rollback, and Railway apply guards. This removes the duplicate 518 s SaaS build, the
release-image rebuild after live tests, and the 808 s public-export image build while preserving
all existing security and deployment checks.

## Security constraints for any provider

- `pull_request` jobs that execute untrusted code keep read-only permissions and cannot receive
  deployment, registry-write, cloud, or AI-review secrets.
- Fork PRs must not write to a cache that main or another tenant trusts. Use separate cache keys,
  read-only credentials, and cache poisoning tests.
- OIDC trust policies must bind repository, workflow, job, and branch or environment. No long-lived
  AWS, R2, S3, Depot, or runner registration secret belongs in repository variables.
- `workflow_run` jobs remain privileged gates. They must validate repository, event, branch, source
  SHA, artifact checksum, and deployment state before reading or writing external systems.
- Preserve exact SHA-pinning of every action, least-privilege job permissions, `ai-review` staging
  and publish isolation, `dist/assemble-public.sh`, and the CI verification scripts.

## Public references

- [GitHub Actions billing](https://docs.github.com/en/billing/managing-billing-for-your-products/managing-billing-for-github-actions/about-billing-for-github-actions)
- [GitHub Actions cache limits](https://docs.github.com/en/actions/using-workflows/caching-dependencies-to-speed-up-workflows)
- [RunsOn pricing](https://runs-on.com/pricing/), [Blacksmith pricing](https://www.blacksmith.sh/pricing/),
  [Depot pricing](https://depot.dev/pricing), [Namespace pricing](https://namespace.so/pricing/),
  [WarpBuild pricing](https://www.warpbuild.com/pricing), and [BuildJet pricing](https://buildjet.com/for-github-actions)
- [Hetzner Cloud pricing](https://www.hetzner.com/cloud/), [Scaleway pricing](https://www.scaleway.com/en/pricing/),
  [Buildkite pricing](https://buildkite.com/pricing), and [Cirrus CI pricing](https://cirrus-ci.org/pricing/)
- [Cloudflare R2 pricing](https://developers.cloudflare.com/r2/pricing/), [Amazon S3 pricing](https://aws.amazon.com/s3/pricing/),
  and [Turborepo remote caching](https://turborepo.com/docs/core-concepts/remote-caching)
