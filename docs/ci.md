# Continuous integration

`.github/workflows/ci.yml` runs every check of a pull request and of a push to `main` as **one job
on one machine**. [Turborepo](https://turborepo.com) (`turbo`, pinned in the root `package.json`)
runs the checks as tasks, all at once, and skips the ones whose inputs did not change since a run
that passed.

- Task commands: [`tests/ci/tasks.sh`](../tests/ci/tasks.sh) (one `task_<name>` function each).
- Task graph, inputs, environment: [`turbo.json`](../turbo.json).
- Invariants (one job, every task wired, strict environment, cache rules):
  [`tests/ci/verify-dist-and-workflows.sh`](../tests/ci/verify-dist-and-workflows.sh) and
  [`tests/ci/verify-task-graph.sh`](../tests/ci/verify-task-graph.sh), run by the `workflow-lint`
  task.

## Tasks

| task | what it checks |
|---|---|
| `server-rust` | `server/`: fmt, clippy, tests, cargo-audit, cargo-deny, Trivy secret scan |
| `cli-rust` | `cli/`: fmt, clippy, tests, cargo-audit, cargo-deny |
| `rust-deps` | dependency policy of both crates (`deny.toml`) |
| `e2e-phase0` | josh filter feasibility suite (`tests/phase0`) |
| `e2e-core` | gateway end-to-end suite, permissions and data scenarios (`tests/e2e/run-core.sh`) |
| `e2e-oidc` | OIDC login suite (`tests/e2e`) |
| `e2e-multitenant` | SaaS image, tenant isolation (`tests/e2e/run-multitenant-e2e.sh`) |
| `dist-checks` | distributable image: packaging, startup, `verify-dist-and-workflows.sh` image part |
| `e2e-security` | attack suite against the distributable image (`tests/e2e/run-security.sh`) |
| `e2e-load` | quick load profile with its thresholds (`tests/e2e/run-load.sh`) |
| `image-scan` | Trivy scan of the distributable image (fails on fixable HIGH/CRITICAL) |
| `public-export` | open-source export: assembly, Rust checks of the export, image smoke test |
| `public-sync` | public repository synchronisation scripts (stubbed GitHub) |
| `workflow-lint` | Trivy config, actionlint, zizmor, workflow invariants, task graph test |
| `web` | `web/`: npm audit, signatures, types, lint, tests, build |
| `idp` | test identity provider (`tests/idp`) |
| `sbom` | CycloneDX bill of materials (pushes to `main` only, uploaded as an artifact) |

The security and permission suites (`e2e-core`, `e2e-security`, `server-rust`, `image-scan`, ...)
are blocking like every other task: any failure fails the job.

## What runs: inputs and result cache

Each task lists its `inputs` in `turbo.json` (glob patterns). Turborepo hashes those files, the
files every task depends on (`globalDependencies`: `ci.yml`, `turbo.json`, `package*.json`,
`tasks.sh`, `deny.toml`, `.trivyignore*`) and the tool versions (`globalEnv`). A task whose hash
matches a run that passed is **not run again**: its log is replayed from the cache.

- Change only `web/`: `web` and `sbom` run, the rest is cached.
- Change `server/`: every Rust and image task runs; `web`, `idp`, `e2e-phase0` are cached.
- Change only documentation outside the inputs: every task is cached.
- Change a global file (`ci.yml`, `turbo.json`, `tasks.sh`, ...): everything runs.

`verify-task-graph.sh` checks these cases on a throwaway copy of the repository.

The cache (`.turbo/cache`) is kept between runs with `actions/cache` (key
`turbo-v1-<run id>`, restored from the newest `turbo-v1-*` entry). A pull request's cache is not
readable from `main`, so on a push to `main` the workflow downloads the `turbo-cache` artifact of
the merged pull request's run (same repository only) and merges it: a merge whose content was
already checked in the pull request runs nothing again. Entries older than 14 days are pruned.

To run everything regardless of the cache: **Actions → ci → Run workflow** with *Run every task*
checked (default), or bump `CI_CACHE_SALT`.

## Parallel run on one machine

All tasks start together (`--concurrency` = number of tasks + 1), **whatever the number of
cores**: most suites spend their time waiting (containers starting, network round trips, timers),
so the limit is memory and isolation, not cores.

What would compete for the CPU goes through a **compute queue** (`compute <priority> <command>` in
`tasks.sh`): one heavy step at a time, in priority order (1 host binaries, 2 distributable image,
3 SaaS image, 4 clippy and test builds, 5 public export checks, 6 web build). Shared results are
built once per run and reused: the gateway and CLI binaries, the distributable image
(`git-acl-dist:ci`, used by `dist-checks`, `e2e-security`, `e2e-load`, `image-scan`, `sbom`),
the export image. Docker images use BuildKit's layer cache in the GitHub Actions cache, so an
unchanged Rust build inside an image is not compiled again.

Isolation between suites that run together:

- each suite has its own Docker Compose project (`GITACL_E2E_PROJECT`, `GITACL_*_PROJECT`), its
  own host ports (chosen free at start) and its own working directory;
- Trivy (one shared database) and image builds take a lock (`locked`);
- the load suite's thresholds are unchanged; its timing scenarios measure the gateway, which runs
  in its own container.

When Turborepo stops a run (cancellation), each task stops its whole process tree, so no orphaned
suite keeps the step open.

## Measuring a task

**Actions → ci → Run workflow** with *profile* checked runs the tasks one at a time and records,
per task, its duration, the machine's CPU time during the task (containers included), the average
number of busy cores, and the peak memory added ([`tests/ci/measure.sh`](../tests/ci/measure.sh)).
The job summary shows the tables (tasks, machine use, compute queue). Locally:

```sh
npm ci
CI_MEASURE=1 npx turbo run e2e-phase0 --force --concurrency=1
cat .ci-out/measures.tsv
```

## Measures

<!-- MEASURES -->

## Switching to another machine

The job runs on `${{ vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}`: the repository variable
`GITFACET_CI_RUNNER` (Settings → Secrets and variables → Actions → **Variables**) holds a runner
label; when it is unset or empty, GitHub's `ubuntu-latest` is used. Deleting the variable switches
back. Nothing else in the workflow depends on the machine (the plan step prints the number of
cores, memory and free disk in the job summary).

<!-- PROVIDER -->

## Adding a task

1. Add `task_<name>()` to `tests/ci/tasks.sh` and the name to `TASKS`; add what it needs to
   install to `needs()`.
2. Add `"<name>": "bash tests/ci/tasks.sh run <name>"` to the `package.json` scripts.
3. Add the task to `turbo.json` with its `inputs` and `"outputs": []`.
4. Put CPU-heavy commands behind `compute <priority>`; give the task its own Compose project and
   ports if it starts containers.
5. Add a case to `verify-task-graph.sh` if its inputs are not obvious.

`verify-dist-and-workflows.sh` fails if one of steps 1 to 3 is missing.

## Adding a task that calls an outside service (automated reviewer)

A task that sends the pull request to an outside service (for instance an automated reviewer)
fits the same model: it starts with the other tasks, needs no build, uses almost no CPU, and so
does not lengthen the run unless it is the longest task.

1. **Task.** Add it as above, with `dependsOn` empty and no `compute`. Its inputs are what it
   reviews (for example `["**"]`, or the diff it reads).
2. **Never cached.** Add its name to `UNCACHED_TASKS` in `tasks.sh` and set `"cache": false` in
   `turbo.json`: it runs on every commit and again on a re-run of the same commit (GitHub
   **Re-run jobs**: the other tasks then come from the cache, the reviewer runs again). Only
   `UNCACHED_TASKS` may set `cache`.
3. **Secret visible to this task only.** `turbo.json` uses `"envMode": "strict"`: a task receives
   only the variables of `globalPassThroughEnv` and `globalEnv`, plus its own `passThroughEnv`
   (and a few system ones: `PATH`, `HOME`, `npm_*`, `TURBO_*`). Declare the key on the task only:

   ```json
   "reviewer": {
     "cache": false,
     "inputs": ["**"],
     "outputs": [],
     "passThroughEnv": ["REVIEWER_API_KEY"]
   }
   ```

   and give it to the *Run tasks* step of `ci.yml` (`REVIEWER_API_KEY: ${{ secrets.<name> }}` in
   its `env:`). The test suites then do not see it. `verify-dist-and-workflows.sh` fails if a
   per-task variable also matches a shared pattern (`GITHUB_*`, `CI_*`, ...) or is declared by
   two tasks, so pick a name outside those patterns.
4. **Missing key.** Pull requests from Dependabot or forks get no secrets: the task should print
   a notice and exit 0 when the key is empty. As it is never cached, the next run with the key
   reviews again.
5. **Blocking or not.** By default the task is blocking: its failure fails the job. The run uses
   `--continue`, so a failure does not stop or hide the test suites: they finish and show their
   result. To make it non-blocking, add its name to `CI_NONBLOCKING_TASKS` in the *Run tasks*
   step: a failure then becomes a warning in the job summary and the job stays green (honoured
   only for `UNCACHED_TASKS`; a test suite's failure always fails the job).
6. **Duration.** The job has `timeout-minutes: 60`; a task that may take up to about 55 minutes
   leaves little margin after setup and may need a higher limit.

**Limit of the filtering.** Turborepo's filtering keeps the key out of the suites' environment; it
is not a security boundary. Every task runs as the same user on the same machine, so code from
the pull request (run by the suites) could read another process's environment
(`/proc/<pid>/environ`) while the reviewer runs, and a same-repository pull request can edit
`ci.yml` itself. GitHub withholds secrets from fork and Dependabot pull requests; for
same-repository pull requests, the protection is that their authors already have write access.

## Running locally

```sh
npm ci                                   # installs turbo (root package.json)
npx turbo run e2e-phase0 idp public-sync # any tasks; cached when their inputs did not change
npx turbo run web --force                # ignore the cache
```

Tasks need the same tools as in CI (Docker, Rust for the Rust tasks, Trivy, actionlint, zizmor
for `workflow-lint`). Results go to `.ci-out/` and `.turbo/` (both ignored by Git).
