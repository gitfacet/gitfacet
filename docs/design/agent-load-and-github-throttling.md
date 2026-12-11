# Agent load: GitFacet's throughput limits and how GitHub throttles Git

Status: research notes, December 11, 2026. Nothing here is implemented yet.

## The problem

A load test of GitFacet under realistic agent traffic found:

- permissions were always respected and the service never crashed;
- Git commands are handled one at a time, about **31 per minute in total**;
- a push takes **80 to 130 seconds**;
- **5 pushes per minute are enough to block the whole service**.

The question was whether GitHub itself can carry agent-scale traffic, or whether the limit is ours.
Short answer: GitHub can, the limit is in GitFacet's push path.

## Why GitFacet stalls

1. **One josh process per workspace.** `server/modules/josh-pool` runs one `josh-proxy` per active
   workspace (`JOSH_POOL_MAX_WORKERS` defaults to 1, Railway sets 4, but that is across
   workspaces). Every read and push of a workspace goes through that process, started with
   `--gc --require-auth`, so each call also talks to GitHub. This is the most likely cause of the
   one-at-a-time behavior; josh's internal locking has not been verified.
2. **Two push slots, refused rather than queued.** `max_concurrent_pushes` defaults to 2
   (`server/crates/gateway/src/limits.rs`) and `try_push` does not wait. At about 100 s per push,
   two slots handle about 1.2 pushes per minute. Five pushes per minute is about 500 s of work for
   120 s of capacity.
3. **Several josh round trips per push** (`server/crates/gateway/src/push.rs`): fetch the filtered
   view at H, fetch H unfiltered, replay the commits, push through josh to GitHub, re-read and
   re-filter the new tip. The push is written only as a fast-forward from H: if `main` moved
   during those ~100 s, nothing is written, so concurrent agents fail more often the slower a push
   is.
4. **Rate limit per identity.** `GITACL_PUSHES_PER_MINUTE` defaults to 6 per identity, in line
   with GitHub's guidance, but the push slots run out first.
5. **Repacking blocks pushes** (see below).

Where exactly the 80 to 130 seconds go has not been measured yet. Next step: time each push step.

## What GitHub enforces

Source: GitHub's repository limits page. Only two limits are enforced:

| Limit | Value | Kind |
|---|---|---|
| Push size | 2 GB | Enforced (GitFacet uses the same cap, D26) |
| Single object (file) | 100 MB, 1 MB recommended | Enforced |
| Push rate | 6 pushes per minute per repository | Recommended |
| Git reads (clone, fetch) | 15 per second per repository | Recommended |
| Pull request merges | 1 per minute | Recommended |
| On-disk size, branches, directory width and depth | 10 GB, 5,000, 3,000, 50 | Recommended |

- Git operations do not use the REST API rate limit.
- Going over a recommended limit gives "throttled repository performance", not refusals. GitHub
  publishes no 429, lockout or fixed cap for Git operations.
- Unauthenticated traffic got lower limits in May 2025, and in October 2026 some unauthenticated
  Git over HTTPS may temporarily have to authenticate. GitFacet always calls GitHub with a token,
  so neither applies.
- Possible risk, not documented: every GitFacet push reaches GitHub with one service token. If
  GitHub's dynamic slowdown applies per account, one busy workspace could slow the others.

## How GitHub's throttle works

GitHub's throttle is not a quota: it is a consequence of how repositories are stored (Spokes).

- Each repository is copied on several servers (5 by default). A push that updates a branch must
  be agreed by every healthy copy (three-phase commit), so the slowest copy sets the pace.
- Until October 2026 each write held a repository-wide lock: one write in flight at a time per
  repository. In 2017 one branch update cost about a third of a second, and the target was "a few
  updates per second" per repository.
- Background work competes with user pushes: one push to `main` can trigger over 100 internal
  updates (test merges for open pull requests). GitHub groups them and gives user pushes priority.
- When a repository is overloaded, writes queue behind the lock, slow down, and finally time out.
  No per-user, per-token or CPU-time budget is described.

### What GitHub changed for agent traffic (October 2026)

Pushes grew from 0.69B to 3.35B per month in one year. GitHub:

- **locks per branch instead of per repository**: only writes to the same branch wait on each
  other; writes to different branches got 3 to 4 times more throughput;
- **serves reads from cache servers** warmed from Azure Blob storage (repositories see 100 to 1,000
  reads per write);
- **moved maintenance (repacking, garbage collection) to separate workers**, off the servers that
  serve live requests;
- **keeps only the branch update on the push's critical path**; storing objects, connectivity
  checks and secret scanning run in parallel. Up to 35 times more write throughput in internal
  benchmarks.

## Repacking

Git stores content as objects, grouped in compressed **packfiles** (`.pack`). Each push or fetch
adds one, and many packfiles slow Git down. `git repack` merges them into one, removes duplicates
and deletes the old files; it costs CPU, disk and time.

josh-proxy cannot read its internal repository beyond 32 packfiles (the "slotmap" error). Each
clone adds one packfile and each push adds two, so the gateway repacks josh's repository itself
(`server/crates/core/src/maintenance.rs`):

- at 20 packfiles (`GITACL_REPACK_SOFT_PACKS`), a background repack after an operation;
- at 28 packfiles (`GITACL_REPACK_HARD_PACKS`), new operations wait for the repack; if it takes
  too long, the client gets `503` with `Retry-After: 5`;
- pushes share a per-workspace lock and a repack needs it alone, so a repack waits for running
  pushes and pushes wait for a running repack.

Under agent load the pack count fills up fast, repacks come more often, and each one stops that
workspace's pushes while it runs.

## What this means for GitFacet

- GitHub only serializes writes to the same branch. GitFacet sends every push to the one served
  branch, so pushes queue at GitHub too. Pushing each agent to its own branch and merging later
  avoids both queues.
- GitFacet has the design GitHub just moved away from: one josh process handling all of a
  workspace's traffic, repacking on the live path with an exclusive lock, and filtering on every
  request.
- Candidate fixes, mirroring GitHub's:
  1. measure each push step, then cut the per-push josh round trips (cache what can be reused,
     write to GitHub directly rather than through josh);
  2. queue pushes instead of refusing them, and retry on the server when `main` moved
     (re-check the change against the new tip);
  3. make only writes to the same branch wait on each other, and support per-agent branches;
  4. move repacking off the live path (repack a copy and swap it in) or remove josh's
     32-packfile limit;
  5. serve reads from a cache, or from more than one josh per busy workspace.

## Sources

- [GitHub repository limits](https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits)
- [The bridge to agent-scale Git infrastructure (October 2026)](https://github.blog/engineering/architecture-optimization/the-bridge-to-agent-scale-git-infrastructure/)
- [Building Git infrastructure for agent-scale development (October 2026)](https://blog.github.com/engineering/architecture-optimization/building-git-infrastructure-for-agent-scale-development/)
- [Stretching Spokes (2017)](https://github.blog/engineering/stretching-spokes/)
- [Updated rate limits for unauthenticated requests (May 2025)](https://github.blog/changelog/2025-05-08-updated-rate-limits-for-unauthenticated-requests/)
- [Some Git over HTTPS may temporarily require authentication (October 2026)](https://github.blog/changelog/2026-10-19-some-git-over-https-may-temporarily-require-authentication)
- [Community discussion: rate limit on Git clones](https://github.com/orgs/community/discussions/44515)
- [josh-proxy reference](https://josh-project.github.io/josh/reference/proxy.html)
