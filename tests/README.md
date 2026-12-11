# Tests

| Suite | What it verifies |
|---|---|
| [`phase0/`](phase0/README.md) | The josh assumptions git-acl relies on, against a real `josh-proxy`: filtered views, push, time cutoffs, revocation, potential leaks. |
| [`idp/`](idp/README.md) | Identity token verification (Google sign-in) that the gateway must enforce, against a mock identity provider. |
| [`e2e/`](e2e/README.md) | The Rust gateway in `server/`, built as-is, in front of a hardened `josh-proxy` and an upstream Git server: 13 scenarios (including the real `etdej/git-acl-demo` repo) and local proxy harness subcommands (`up`, `inspect`, `reset`, `proxy-test`, `self-test`, `down`); gaps against the MVP spec are tracked separately. |
| [`e2e/run-load.sh`](e2e/README.md#load-and-robustness-suite-run-loadsh-load) | Load and robustness of the distributable image (stress test of December 11, 2026): read and push cost, saturation, shutdown, long pushes, isolation under load, restart, cold start. Not part of `tests/run.sh`; runs in CI (quick profile) and in the manual `load` workflow (large profile). |

```bash
tests/run.sh
```

Runs all three suites in sequence (about five minutes, plus one minute the first time to compile
the gateway) and exits non-zero if any fails. Prerequisites: `bash`, `git`, `docker` (with
`docker compose`), `node` 22 or newer, `npm`, `curl`, and `perl`. Everything started by the suites
is torn down on exit.

Details, options, and running a single scenario: see each suite's README. In CI, every suite is a
task of [`tests/ci/tasks.sh`](ci/tasks.sh), run in parallel by Turborepo: see
[`docs/ci.md`](../docs/ci.md).
