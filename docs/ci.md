# Continuous integration

`.github/workflows/ci.yml` has two jobs. The required `ci` check runs the complete
Turborepo task list on one runner. The `ai-review` job is parallel and isolated because it is the
only job with `pull-requests: write` and `OPENROUTER_API_KEY`. It stages the reviewer implementation
from the trusted base Git object and runs only the standard-library reviewer snapshot.

The heavy runner is selected with `GITFACET_CI_HEAVY_RUNNER`, then `GITFACET_CI_RUNNER`, and finally
`ubuntu-latest`. The isolated reviewer uses `GITFACET_REVIEW_RUNNER` and defaults to ephemeral
`ubuntu-latest`, keeping it off the PR-code runner. An Apple-silicon M1 runner can set
`GITFACET_LOCAL_CACHE=1` and use persistent `/ci-cache/turbo`, BuildKit's `buildkitd` endpoint
through `GITFACET_BUILDKIT_ADDR`, and a prewarmed `sccache`. The workflow detects matching Node,
Rust, cargo tools, Trivy, actionlint, and zizmor versions and skips downloads when they are already
installed. GitHub Actions cache is used for `.turbo/cache` on the hosted fallback, keyed by
operating system and architecture.

- Task commands live in [`tests/ci/tasks.sh`](../tests/ci/tasks.sh).
- The task graph and strict environment are in [`turbo.json`](../turbo.json).
- Workflow and graph invariants are checked by [`tests/ci/verify-dist-and-workflows.sh`](../tests/ci/verify-dist-and-workflows.sh)
and [`tests/ci/verify-task-graph.sh`](../tests/ci/verify-task-graph.sh).

## Tasks

| task | what it checks |
|---|---|
| `server-rust` | `server/`: fmt, clippy, tests |
| `cli-rust` | `cli/`: fmt and tests |
| `rust-deps` | cargo-audit and cargo-deny |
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
| `workflow-lint` | actionlint, zizmor, Trivy configuration, and CI invariants |
| `web` | web audit, signatures, types, lint, tests, and build |
| `idp` | test identity provider checks |
| `sbom` | CycloneDX inventory, added on pushes to `main` and full manual runs |

Every task is blocking. Turborepo runs the task array with concurrency 20. The task helpers use
locks and a priority queue for CPU-heavy Rust and image work, while isolated Docker and network
suites run concurrently on the same host. A single Docker daemon and shared `server/target/` are
used, so no image tarballs or registry transfers are needed between shards.

## Task selection and cache behavior

Pull requests and ordinary pushes build the list from `bash tests/ci/tasks.sh list`. A push to
`main`, or a manual run with `full_run` enabled, adds `sbom`. `GITFACET_DIST_RELEASE_EDIT` is set
from `tasks.sh dist-release-edit` for pull requests, preserving the distribution-release behavior.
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

## Optional Rust build pilot

This branch compares Bazel with two experimental Cargo/Turbo task graphs. Local development,
required checks, the production Turbo graph and the public export still use the existing commands.
Keep Cargo as the source of dependency versions. The root [Bazel module](../MODULE.bazel) uses
`rules_rust` 0.75.0 and `crate_universe` with the server manifest and lockfile. No Bazel files
are needed under `server/`.

### Reproduce

Use Rust 1.99.0, Bazel 9.3.3 (or Bazelisk), Python 3, Git and a native C/C++ toolchain.
The targets cover macOS arm64 and Linux x86-64. In a Linux container, run with `--init`
so terminated grandchildren are reaped. On macOS, put the actual Git executable first in
`PATH` because the system developer-tools shim can inject environment variables.

```sh
export RUSTUP_TOOLCHAIN=1.99.0
python3 scripts/check-bazel-pilot.py
bazel test --config=pilot --lockfile_mode=error //:rust_pilot
```

The [parity check](../scripts/check-bazel-pilot.py) runs Cargo and disables Bazel test-result reuse.
It compares the names and multiplicities of passing tests and rejects ignored tests. Both native
platforms matched 134 tests on the base revision `cb25731`. The [four targets](../BUILD.bazel)
cover 86 ACL unit tests, 7 compilation tests, 1 push-policy test and 40 core tests. Breaking the
demo permissions YAML in a scratch copy caused three expected failures. Restoring it restored
the passing result. Core starts Git, a shell and child processes, so its tests always run locally.

For the concurrent replay use Linux, the pinned Turbo 2.11.13, sccache 0.21.0 and bazel-remote
2.6.4 on `PATH`. Run the parity check first to populate the dependency downloads. Use a short
local temporary path that supports Unix sockets.

```sh
npm ci --ignore-scripts
python3 scripts/bench-bazel-pilot.py
```

The [replay](../scripts/bench-bazel-pilot.py) makes private temporary copies of tracked server
files and builds a seed copy before timing three agents concurrently per configuration. Each
agent gets four build jobs and its own Cargo target directory or Bazel output base. The benchmark
uses a private sccache, a Turbo directory and a gRPC cache on Unix sockets. Only the seed writes
shared test results. Cargo tasks run serially per copy, sharing compilation results via sccache.
The two-task variant caches ACL as one task. The three-task variant separates ACL unit and
integration tests. Both always rerun core. Bazel also caches build actions, including test binaries.
The replay checks which suites ran or were restored and stops on unexpected results.

### Results on 2026-12-18

Median wall time in seconds across three simultaneous copies on one Ubuntu 24.04 x86-64 host
with 12 logical CPUs. Each row follows the previous one in the same copies. Both Turbo variants
are temporary configurations, separate from the full `server-rust` task in CI.

| Change | Turbo, 2 tasks | Turbo, 3 tasks | Bazel |
|---|---:|---:|---:|
| New copy, primed caches | 11.972 | 12.826 | 24.482 |
| Unchanged rerun | 1.517 | 1.526 | 1.855 |
| Core test vector edit | 3.231 | 3.138 | 3.503 |
| First ACL fixture edit | 20.983 | 8.367 | 1.458 |
| Second ACL fixture edit | 13.689 | 2.314 | 1.418 |
| ACL library refactor | 20.427 | 21.999 | 16.085 |

The core edit changes whitespace in JSON embedded with `include_str!`. The next two edits each append
a comment to a permissions fixture. The last edit rewrites `base_name` using `rsplit_once`.
All edits happen in disposable copies. Turbo can restore a passing result without bringing back
the integration test executable, so the first fixture edit can require a build even on a warm agent.

In a separate single-agent check, a fresh Linux copy reused 282 Bazel actions. A second host
running emulated x86-64 Linux also restored all three ACL suites through SSH with uploads disabled.
After a transfer stalled, the retry with compression and a longer timeout succeeded. Emulation is excluded
from the timings. Without an init process, two core checks detected orphaned zombies. The
identical core executable passed all 40 tests in a separate container with `--init`. A full
Bazel restart under emulation timed out. Both native runs passed the complete pilot.
For a shared service, enforce writer permissions on the server and isolate
platforms and toolchains. The benchmark uses disposable local services only.

Keep Cargo and Turbo for now. Relative to the three-task variant, Bazel cost 11.7 extra
seconds on a new copy but saved 5.9 seconds on the ACL library change. An earlier replay
also favored Turbo on new copies (11.16 vs 21.51 seconds). The fixture edit favors Bazel,
but only one of 22 first-parent commits touching these crates between December 11 and 17
changed fixtures without changing ACL library sources, and it also edited a test.
Revisit Bazel for long-lived workers that repeatedly edit shared libraries. These small
samples do not measure whole-PR latency, distributed execution or operational costs.
