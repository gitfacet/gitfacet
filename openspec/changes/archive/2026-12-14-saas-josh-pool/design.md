## Context

Plan: `docs/design/saas-multitenant-blueprint.md` §3; batch B of `docs/design/opus-work-packages.md` §4. This document only records the choices made during implementation and the deviations from the plan.

## Decisions

1. **Port rotation.** The plan (§3.2) attaches a fixed port to each slot (`base + i`). josh-proxy listens without address reuse (`SO_REUSEADDR`): after a josh stops, its port stays unusable for about a minute (connections waiting to close, TIME_WAIT state). With a single slot, taking the slot back therefore found the port busy and returned `Busy` for a minute. Each launch now takes the next free port in a range of 64 ports starting at `JOSH_POOL_BASE_PORT`, in rotation; the "port busy" `ALERTE` is only written if the whole range is taken.
2. **`--require-auth` added to the josh command.** Without it, josh-proxy accepts a request without credentials and passes it to the upstream with its own: the gateway always sends the workspace token, but a neighboring service on the private network (risk O4) must not be able to read the cache without a token.
3. **Six Git settings instead of three.** The environment of each josh carries the plan's three `uploadpack.*` settings, plus `http.followRedirects=false`, `protocol.file.allow=never` and `protocol.ext.allow=never`: the same set as `dist/entrypoint.sh` since batch A.
4. **Interval of the idle task.** 30 s as in the plan, but at most half of `JOSH_POOL_IDLE_SECS` (1 s at least): with `JOSH_POOL_IDLE_SECS=3` (scenario M07), a pass every 30 s would not meet the 6 s wait.
5. **Maintenance triggered by the guard.** `maintenance.maintain` is not called by the lease itself: dropping the guard returned by `PackMaintenance::enter` already triggers it (batch A). The lease only adds the update of `.gitfacet-last-used`.
6. **Privilege-dropping tool (V4).** The `joshproject/josh-proxy:r26.08.28` image (Alpine 3.22) only has busybox's `setpriv`, which does not change user. The SaaS image installs `su-exec` (Alpine package).
7. **`tini` as UID 2001.** The gateway, process no. 1, does not reap the orphan `git` processes left by a stopped josh: they stayed zombies (seen in the test suite). `entrypoint.sh` replaces itself with `su-exec 2001:2001 tini -g -- gitfacet-saas`: `tini` is process no. 1, already without privileges, and no process stays as root.
8. **Volume preparation.** `entrypoint.sh` only takes back the volume root if it does not already belong to git, and runs `chmod` before `chown`: the image starts with `--cap-drop=ALL` plus `CHOWN`, `SETUID` and `SETGID` only. `/cache` belongs to root (0755), `/cache/josh` to git (0700).
9. **Test suite people.** `tenant-saas` only accepts subjects `^user_[A-Za-z0-9]+$` (Clerk identifiers). In `identity-dev`, the subject is the Basic user name: the test suite uses `user_alice` and `user_bob` instead of `alice` and `bob`.
10. **Network timeout.** `GITFACET_CONTROL_TIMEOUT_MS` is bounded from 1 to 60,000 ms; the plan only gave the default.

## Risks / Trade-offs

- **Josh ports reachable from the private network** (O4): josh-proxy listens on all the container's interfaces. `--require-auth` (decision 2) reduces the exposure without removing it: a neighboring service holding a valid GitHub token could go through josh.
- **Josh mirror not repacked**: as for the OSS image, only the working copy (`overlay`) of each cache is maintained.
- **A single instance**: the Railway volume cannot be shared; a restart interrupts the in-progress operations.
- **Revocation delay**: removing a member takes effect within `GITFACET_MEMBERSHIP_TTL_SECS` at most (60 s by default).
