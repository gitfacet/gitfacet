# Publish a machine's GitFacet view to Cloudflare Artifacts

## Problem

Kumo UI, Workers using `env.ARTIFACTS`, ArtifactFS and Claude Code already work with
Cloudflare Artifacts repositories. Giving them the source repository would expose
history outside the agent's grants. Reimplementing GitFacet's historical ACLs in
each client would also introduce several independent security boundaries.

## Goals

- Let a repository admin bind an existing `agent-*` service account to one
  outbound Artifacts projection. Clients use the active native repository with
  zero custom SDK adapters.
- Publish the same deterministic, filtered `main` history the machine receives
  from GitFacet. Advance incrementally and rotate repositories on ACL changes.
- Make retries, cleanup, credential rotation and target status observable without
  returning secrets or raw provider errors.

## Non-Goals

V1 has one direction and one branch. No source backup, `--mirror`, force push,
tag copying, client token distribution, or direct Artifacts writes back to GitFacet.
V2 will consume `cf.artifacts.repo.pushed` through a Queue and Worker and submit
validated changes through `replay.rs`. Multi-push bootstrapping is designed below
and deferred until the single-pack limits and provider behavior have been verified.

## Security and revocation

Only the caller's repository-root admin grant permits configuration, listing,
deletion or manual sync. The service account's own current grants determine the
export. Isolate the reachable graph before any transport can negotiate objects.
Revoke credentials on the old generation, publish rewritten history into a new
one, atomically switch the pointer, and revoke again before asynchronous deletion.
If access disappears, retire the generation without publishing a replacement.
Copies already downloaded by an authorized reader cannot be recalled.

## Capabilities

### New Capabilities

- `cloudflare-artifacts-sync` covers the admin API, leases, export and rotation.

## Impact

The SaaS gateway gains a signed internal operation. The web service gains a
PostgreSQL migration, encrypted credential storage, an opt-in poller and admin
routes. No changes to the Git Smart HTTP protocol or the ACL language.
