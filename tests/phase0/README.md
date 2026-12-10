# Phase 0 Test Harness — josh Assumptions

Verifies, against a real `josh-proxy`, the assumptions git-acl relies on: filtered view,
pushing through a view, time cutoff (`birth_commit`), revocation, commit ID stability,
service token, and direct requests for hidden objects by SHA.

## Prerequisites

- `bash` (3.2 is sufficient), `git`, `docker` with `docker compose`.
- No fixed ports: Docker picks free ports bound to `127.0.0.1`.
- Everything runs in the `gitacl-phase0` compose project and is torn down on exit
  (containers, volumes, network). Test repositories are created in a temporary directory.

## Running

```bash
tests/phase0/run.sh            # all scenarios, summary table, exit code
tests/phase0/run.sh 06 07      # only scenarios 06 and 07
tests/phase0/scenarios/06-octroi-coupure-temps.sh   # single scenario (starts and tears down its own env)
```

Exit code: `0` if all MUST HOLD properties pass, `1` otherwise, `3` if the environment
fails to start. With `STRICT_OBSERVATIONS=1`, an observation mismatch returns `4`.

## MUST HOLD and OBSERVATION

- **MUST HOLD**: property without which the product cannot exist (no content leak, push
  lands at the right path, fast-forward after grant, etc.). A failure yields a non-zero
  exit code.
- **OBSERVATION**: josh behavior recorded as observed (e.g., an out-of-view push is
  silently ignored). Each observation compares observed vs recorded value: `match` or
  `DIFF`. A diff does not fail the suite; it flags that josh changed behavior, typically
  after an upgrade.

## josh Version

Pinned in `versions.env`: `JOSH_TAG` (`joshproject/josh-proxy` image tag) and
`JOSH_DIGEST` (multi-arch index digest). To upgrade:

```bash
docker buildx imagetools inspect joshproject/josh-proxy:<tag>   # "Digest:" line
```

then update both values in `versions.env`. For a one-off test without modifying the file:

```bash
JOSH_TAG=<tag> JOSH_DIGEST=sha256:<digest> tests/phase0/run.sh
```

Other images (upstream Git server built on Alpine, nginx gateway) are pinned in the same
file. If Alpine eventually removes the pinned package versions (`APK_GIT`, `APK_LIGHTTPD`),
building the upstream server fails: update those two values.

## Environment Services

| Service | Role |
|---|---|
| `upstream` | Upstream Git server: `git http-backend` behind lighttpd. `/git/...` open, `/private/...` password-protected for service account `svc`. |
| `josh` | **Hardened** `josh-proxy`: `GIT_CONFIG_*` variables forbid requesting any object that is not a view tip (see scenario 12). Used by all scenarios. |
| `josh-vanilla` | Stock `josh-proxy`, only for comparison in scenario 12. |
| `gateway` | Demo nginx gateway (scenario 10): authenticates, enforces the filter, replaces user credentials with the service token. |

## Scenarios

| # | Verifies |
|---|---|
| 01 | A `::rh/` view contains zero objects from any other directory (content, name, commit message). |
| 02 | Two multi-path views, including excluding a subpath. |
| 03 | Commit messages: fully hidden commit, mixed commit. |
| 04 | Push from a view: right path, rest untouched, no divergence. |
| 05 | Push to a hidden path: upstream is never modified. |
| 06 | Access granted mid-history: time cutoff, fast-forward, two successive grants. |
| 07 | Push through a time-cut view. |
| 08 | Revocation: clean fresh clone, behavior of an existing clone. |
| 09 | Stable commit IDs, including after a clean josh restart. |
| 10 | Gateway and service token in front of a protected upstream. |
| 11 | First-clone latency after cold start (~50 MB). Measurement only. |
| 12 | Direct request for a hidden object by SHA. |
| 13 | Zero-access period (`:rev(<G:empty,...)`), completely empty view, access revoked then re-granted. |
| 14 | "Everything except certain directories" (`:exclude[...]` alone), also combined with time cutoff. |
| 15 | Open directory inside a closed directory, and nested exclude then re-include. |
| 16 | Branches and tags: all served (filtered) through a view, leak via another branch with time cutoff, `@refs/heads/main` URL, push to another branch. |
| 17 | Trap filenames pushed: file named after a hidden directory (**overwrites the directory** with `:exclude[::x/]`, not with `:exclude[::x]`), case, symlink, submodule. |
| 18 | View pinned to an upstream commit (`...git@<commit><filter>.git`), pinned push denied if upstream moved, advanced upstream and conflict, `-o force`. |
| 19 | 32-packfile limit: reproduction, live repack, container restart (~30s). |
| 20 | Forms from 14 and 15 with slashless hidden paths (same views, similarly named sibling, file pushed with hidden directory name, also with slashless include); pinned URL combined with time cutoff (clone, fast-forward, accepted/denied push, advertised ref name). |
| 21 | File moved from an open directory to a closed directory: `:rev(<C:exclude[...,::old/path],_:exclude[...])` erases its prior versions for users who cannot read the destination, bounded in time; push, existing clone, combined with another grant (boundary order), two files in two commits, directory masked file by file from detection command output (file deleted before move stays visible), composite agent view, `git mv` pushed through josh (exact rename only upstream), reorganization inside a hidden directory with no effect on tip ID; exact rename detection command insensitive to `diff.renameLimit`. |
| 22 | Cost of restricting a directory for existing clones (~47 MiB / ~50 MB, 250 commits, ~10% then ~90% content folder): latency, bytes received, rewritten IDs, realignment (`pull --rebase`, plain `git pull` with and without `pull.rebase true`, `rebase --onto`, patch), disk cleanup. Measurement only. |

Scenarios 16 through 22 start with a clean josh restart to stay well below the packfile
limit described below.

## Known Limit: Packfile Count in josh

Every clone and every push adds packfile(s) (`.pack`) to josh's internal repository
(`/data/git/overlay`): one per clone, two per push. Past 32 packfiles, **every push**
through josh fails (`remote: ... The slotmap turned out to be too small with 32 entries`,
push rejected "hook declined"), **even though the commit already reached upstream**;
clones keep working. Scenario 19.

- `--gc` (already passed by the image) repacks at startup and every 60 minutes only:
  roughly 16 pushes are enough to hit the limit between runs.
- Verified fix, without stopping josh and without changing view commit IDs, run as user
  `git` inside the container:
  `GIT_ALTERNATE_OBJECT_DIRECTORIES=/data/git/mirror/objects git -C /data/git/overlay repack -d -n -l --cruft --no-write-bitmap-index`
  (the `--gc` command, plus the mirror declared as alternate object store; without this
  variable, repacking during an in-flight request occasionally fails without damage).
  Never run `git repack -a -d` without `--cruft`: the internal repo has no branches, so
  its objects get deleted and josh stops serving.
- Restarting the container (without wiping `/data`) also resets to 1 packfile. Restarting
  only the `josh-proxy` process stops the whole container (s6 supervisor).
