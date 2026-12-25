# Continuous integration

`.github/workflows/ci.yml` has two jobs. The required `ci` check runs the complete
Turborepo task list on one runner. The `ai-review` job is parallel and isolated because it is the
only job with `pull-requests: write` and `OPENROUTER_API_KEY`. It stages the reviewer implementation
from the trusted base Git object and runs only the standard-library reviewer snapshot.

The heavy runner is selected with `GITFACET_CI_HEAVY_RUNNER`, then `GITFACET_CI_RUNNER`, and finally
`ubuntu-latest`. The reviewer uses `GITFACET_REVIEW_RUNNER` and defaults to ephemeral
`ubuntu-latest`. In this private repository, all three name the self-hosted `mba-m1-arm64`
runner, so `ci` and `ai-review` use no billed minutes. The reviewer is still a separate job that runs
only code from the base commit, but it now shares a persistent machine with pull-request code. Point
`GITFACET_REVIEW_RUNNER` at an ephemeral runner before accepting pull requests from people without
write access. An Apple-silicon M1 runner can set
`GITFACET_LOCAL_CACHE=1` and use persistent `/ci-cache/turbo`, BuildKit's `buildkitd` endpoint
through `GITFACET_BUILDKIT_ADDR`, and a prewarmed `sccache`. The workflow detects matching Node,
Rust, Lean, cargo tools, Trivy, actionlint, and zizmor versions and skips downloads when they are already
installed. GitHub Actions cache is used for `.turbo/cache` on the hosted fallback, keyed by
operating system and architecture.

After caches are restored and before tasks start, CI reports disk usage, removes leftovers from
cancelled runs (including `incremental/` directories and container-owned `tests/e2e/.work` trees),
disables Cargo incremental artifacts, prunes dangling images, unused anonymous Docker volumes, and
transient CI images older than 2 hours, and deletes `server/target`, `cli/target`,
`admin-cli/target` and `runner/target` only when free disk remains below 4 GiB. The public export
reuses existing debug artifacts only when the runner has at least 6 GiB beyond the source size,
excludes `incremental/`, and removes its run-stamped temporary target and image on every exit path.

- Task commands live in [`tests/ci/tasks.sh`](../tests/ci/tasks.sh).
- The task graph and strict environment are in [`turbo.json`](../turbo.json).
- Workflow and graph invariants are checked by [`tests/ci/verify-dist-and-workflows.sh`](../tests/ci/verify-dist-and-workflows.sh)
and [`tests/ci/verify-task-graph.sh`](../tests/ci/verify-task-graph.sh).

## Tasks

| task | what it checks |
|---|---|
| `formal` | Lean proofs and exported vectors, Rust model and production tests, web conformance and route guards |
| `server-rust` | `server/`: fmt, clippy, tests |
| `cli-rust` | `cli/`: fmt and tests |
| `admin-cli-rust` | `admin-cli/`: fmt, clippy, tests |
| `runner-rust` | `runner/`: fmt, clippy, tests |
| `rust-deps` | cargo-audit and cargo-deny on `server/`, `cli/`, `admin-cli/` and `runner/` |
| `e2e-phase0` | josh filter feasibility suite |
| `e2e-core` | gateway end-to-end permissions and data scenarios |
| `e2e-oidc` | OIDC login suite |
| `e2e-multitenant` | SaaS image and tenant isolation |
| `dist-checks` | distributable image packaging and startup checks |
| `e2e-security-1` / `e2e-security-2` | parallel halves of the security suite, each ending with T-FUITE-05 |
| `e2e-load-1` / `e2e-load-2` / `e2e-load-3` | the three load-suite groups |
| `image-scan` | Trivy vulnerability and secret scans |
| `public-export` | open-source export, Rust checks, and image smoke test |
| `public-sync` | public repository synchronization checks |
| `workflow-lint` | actionlint, zizmor, Trivy configuration, CI invariants, shell tests of the Kani job, and unit tests of the AI reviewer and load campaign tooling |
| `web` | web audit, signatures, types, lint, tests, and build |
| `idp` | test identity provider checks |
| `sbom` | CycloneDX inventory, added on pushes to `main` and full manual runs |

Every task is blocking. Turborepo runs the task array with concurrency 20. The task helpers use
locks and a priority queue for CPU-heavy Rust and image work, while isolated Docker and network
suites run concurrently on the same host. A single Docker daemon and shared `server/target/` are
used, so no image tarballs or registry transfers are needed between shards.

## Formal verification

Run `npm run formal` with Rust, Node 24 and Lean 4.36.0 installed. CI reuses the pinned Lean
toolchain when available or installs it using checksum-verified Elan 4.5.0 on Linux x86-64 or
ARM64. The blocking task shares the web dependency lock and runs
[`verify.sh`](../formal/scripts/verify.sh) in the compute queue with `SKIP_KANI=1`.
Changing the Lean model invalidates `formal`. Changing the exported vectors also invalidates `web`.

The separate [`formal-kani` workflow](../.github/workflows/formal-kani.yml) runs
[`verify-kani.sh`](../formal/scripts/verify-kani.sh) on manual dispatch, and on pull requests and
pushes to `main` that change `server/`, `formal/` or the workflow. It is not a required check: a
required one would stay pending on the pull requests that this filter skips. It uses the heavy
runner without a hosted fallback, because hosted minutes are billed. The job verifies the checksum
of the Kani 0.68.0 bundle for x86-64 or ARM64 on installation and restores the matching Rust nightly
on cache hits. Only pushes to `main` can save the verifier cache.

On ARM64, Kani needs glibc 2.39 or later (Ubuntu 24.04). Two proofs peak close to 6 GB of memory.
The job first checks that 8 GiB of disk are free, like the `load` jobs.
On a self-hosted runner it then takes a machine-wide lock in the first writable directory among the
fixed paths `/ci-cache`, `/ci-cache/cargo` and `/ci-cache/turbo`. All runners of one host must mount
`/ci-cache` with the same permissions, so that they pick the same directory. If none is writable, the
job warns and uses `/tmp`, which only covers runners that share `/tmp`. If the lock is still held
after 50 minutes, the job fails without running Kani. Otherwise it waits for a quiet machine
([`wait-for-quiet-machine.sh`](../formal/scripts/wait-for-quiet-machine.sh)):
three samples in a row with a load below the number of CPUs (at least 4, or `QUIET_MAX_LOAD`) and
6 GB of free memory. The lock and this wait share the same 50 minutes; once the job holds the lock,
the proofs start at the end of that time even on a busy machine.
Each proof is limited to 8 GB and 7 minutes (`KANI_TIMEOUT_SECONDS`), so that four proofs can time out
and still be reported before the 90-minute limit of the job. Slow proofs run alone; the
others share the CPUs (`KANI_LIGHT_JOBS`, `KANI_HEAVY_JOBS`). Kani, its Rust toolchains and its build
directory stay in the job's own workspace, which it empties at the end.
[`test-formal-kani.sh`](../tests/ci/test-formal-kani.sh) checks these rules without Kani.

## Task selection and cache behavior

Pull requests and ordinary pushes build the list from `bash tests/ci/tasks.sh list`. A push to
`main`, or a manual run with `full_run` enabled, adds `sbom`. The live delivery workflow starts
directly from a successful `ci` push run and decides independently whether shipped inputs changed.
The SaaS delivery workflow also starts from that successful `ci` run and handles staging and
production image delivery. The two workflows run in parallel, so live E2E does not gate the SaaS
workflow and the SaaS workflow does not consume a live artifact.
The manual `profile` input adds Turborepo's `--profile` flag. `full_run` adds `--force`, and a
`main` push forces `sbom` so its release artifact is always produced.

The workflow first runs `turbo run --help` to confirm the installed Turbo 2.11.13 cache option.
When `/ci-cache/turbo` (or `GITFACET_TURBO_CACHE_DIR`) is writable on a local runner, the task
cache is stored there and `.turbo/runs/*.json` remains in the workspace for the summary. Pull
requests run with `--cache=local:r` (or `--cache=local:` on non-`main` `full_run`) so untrusted PRs
can read `main`'s cache hits without writing into `/ci-cache/turbo`, whereas trusted `main` runs
use `--cache=local:rw` (`--cache=local:w` on `full_run` or `sbom`) and prune cache entries older
than 14 days (`-mtime +14 -delete`). The hosted fallback restores and saves `.turbo/cache` with an
OS-and-architecture key (saving only on `main`). `GITFACET_TURBO_CACHE_DIR` and `TURBO_CACHE_DIR`
are pass-through variables in `turbo.json`, so changing cache placement does not invalidate task
results.

After the run, the job writes a Markdown table with Task, Status, Cache, and Duration to the step
summary. Pushes to `main` upload `.ci-out/sbom` as the 90-day `sbom` artifact.

## Security boundaries

The `ai-review` job checks out with `persist-credentials: false`, reads reviewer files from the
base commit, and scopes `OPENROUTER_API_KEY` to the reviewer start step on `GITFACET_REVIEW_RUNNER || 'ubuntu-latest'`.
It never invokes scripts from the pull-request tree. The `ci` job has `contents: read`, uses one
checkout, and runs with no permissive error handling.

Pull-request code and production credentials share the `mba-m1-arm64` machine. This is an accepted
risk: the repository is private, forks are disabled, so only people with write access can run code
there, and no job may use billed GitHub-hosted minutes. The `cd-saas` production deployments already
work this way. The PostgreSQL backups follow the same trust model, with the database URL, the
encryption key and the storage keys. Both use `GITFACET_CD_RUNNER` before `GITFACET_CI_RUNNER`, so
naming a separate machine in `GITFACET_CD_RUNNER` moves deployments and backups away from
pull-request code without a workflow change. Do that before giving write access to anyone who must
not reach production data.

Because jobs share that machine, a step that runs `docker login` first points `DOCKER_CONFIG` at a
private temporary directory and removes it on exit, so no registry token reaches
`~/.docker/config.json`. `verify-dist-and-workflows.sh` rejects any other login.

All third-party actions are pinned to full commit SHAs. Scanner archives select the checksum for
`x86_64` or `aarch64|arm64`, download into `$RUNNER_TEMP`, and reject unsupported architectures.
When `GITFACET_BUILDKIT_ADDR` is set, CI creates an ephemeral remote BuildKit builder and removes it
with an `always()` cleanup step. Otherwise it uses the pinned setup-buildx action.

## Running locally

```sh
npm ci --ignore-scripts
bash tests/ci/tasks.sh install-scripts
bash tests/ci/tasks.sh prereqs
npx turbo run $(bash tests/ci/tasks.sh list) --concurrency=20 --log-order=grouped --output-logs=new-only --summarize --continue
```

To force every task, add `--force`. To inspect resource use, add `--profile` and read the generated
`.turbo/runs/*.json` files and `.ci-out` measurements.

### Focused Rust tests in trusted worktrees

Run these commands at the repository root with Node, npm, Git and Rust installed.

```sh
npm ci --ignore-scripts    # once per worktree
npm run test:rust
npm run test:rust -- --force    # rerun all three tasks and refresh the local results
```

The [local graph](../tests/ci/turbo-rust.json) runs ACL unit tests, ACL integration tests and
Core tests serially. A fixture edit invalidates only ACL integration results. ACL sources, Cargo
manifests, the lockfile, compiler version and Rust flags affect both ACL tasks. Core exercises Git
and operating-system processes, so it always runs. CI checks the full server workspace with default
features before compiling and running the `telemetry` suite, plus the CLI. Edits to `server/README.md` or `cli/README.md`
alone no longer invalidate those two CI tasks.

Only trusted worktrees of the same clone should share results. Turbo stores successful ACL logs in
`$(git rev-parse --git-common-dir)/gitfacet-rust-tests`. Each run removes Turbo entries there
older than 14 days by modification time. Use `--force` after changing external Cargo configuration.
Cargo build files and executables always stay in the current worktree's `server/target`.

With optional sccache 0.21 or later, the Cargo adapter normalizes the checkout prefix in compiler
keys and Rust diagnostics. It preserves checkout-specific paths read through `env!` for manifests
and targets so tests open their own fixtures. Custom Rust flags, another wrapper or an explicit
`SCCACHE_BASEDIRS` setting skip automatic normalization. The default local compiler cache size
is 8 GiB when the adapter starts sccache. Existing servers retain their settings. This limit
excludes Turbo logs and each worktree's build files.
