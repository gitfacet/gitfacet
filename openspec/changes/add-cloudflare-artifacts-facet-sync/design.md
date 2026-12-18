# Outbound Artifacts projection

## Authority and identity

GitFacet remains authoritative for commits, history periods, directory membership
and permissions. Deploy migration 0011 and the gateway before enabling the worker.
Configure a dedicated 32-byte random AES key as 64 hex digits in
`FACET_SYNC_ENCRYPTION_KEY`, the existing `INTERNAL_API_SECRET` (at least 32
characters), `APP_URL` and an HTTPS `GITACL_GATEWAY_INTERNAL_URL`. The latter
falls back to `GITACL_GATEWAY_URL` or `GITACL_PUBLIC_URL`. Keep the encryption
key outside PostgreSQL. Re-encrypt stored values before replacing that key.

The base path is `/api/org/repos/[id]/sync-targets`. For each request, resolve
active organization membership and the signed-in identity, an enabled repository
of that organization serving `main`, then the directory and root `.permissions`
at its current head. Apply `mayEditDirectory` to that caller. Organization role,
agent ownership and legacy directory admin flags confer no extra permission.
Mutations check the exact browser origin.

- GET lists public status and the active name. No credential, ciphertext, machine
  identifier, upstream name or raw provider diagnostic is returned.
- POST accepts `serviceAccountName`, `accountId`, `namespace`, `repoPrefix` and
  `apiToken`. Resolve a service entry and its `mch_*` subject at that same head,
  then verify the database binding to the workspace and repository. Only the API
  token may change in place. Delete and recreate to change the destination.
- POST `/[targetId]/sync` marks the target due immediately. DELETE `/[targetId]`
  schedules credential revocation and removal. Mutations return 202 with the
  target ID and start a run after the response. A live lease excludes mutations.
  Status remains available until deletion succeeds.

Use one private namespace under trusted administration. Consumers must resolve
`active_remote_repo` on change and use read-only repo credentials. A principal
with an account API token or unrestricted Workers binding can bypass repo-token
revocation. Never grant such capabilities to an untrusted agent. V1 assumes no
external writers, token issuers during retirement or name reuse behind the worker.

## Signed gateway exchange

Each `POST /internal/facet-push` is subject to the same 4 KiB JSON body cap,
60-second clock tolerance, nonce replay cache and shared HMAC-SHA256 verifier as
`/internal/cache-purge`. Sign the exact method, path, Unix timestamp, nonce and
hex SHA-256 body digest separated by newlines. Use HTTPS with redirects disabled.
The OSS gateway without an internal secret returns 404.

1. Send `inspect` with workspace ID, public repository path, issuer, machine ID,
   service name, previous filter hash and previous tip. The SaaS resolver checks
   the machine's repository, then the gateway verifies the workspace and branch.
   Resolve the service by issuer and subject, require the bound name and use the
   ordinary native projection with content lag disabled. Only the gateway computes
   the filter hash from canonical period rules. An empty or hidden view yields
   `revoked`. Transient resolution errors are retried.
2. Return an action and snapshot of `main_head`, `filter_hash` and `facet_tip`.
   Push requests include that snapshot, the destination and an ephemeral write
   token. Repeat resolution and projection. Reject a changed snapshot or a
   destination outside the exact Cloudflare Git URL pattern. An arbitrary client
   cannot supply a source path, branch, revision expression or ACL.
3. Hold a facet reader guard while exporting, then serialize the final upstream
   head check and push with gateway writes. The gateway deadline is 90 seconds.
   An external source update can still race the remote transaction. The next
   successful run reconciles it. Polling provides eventual revocation.

## Reachability boundary

Resolve only
`refs/namespaces/facets/refs/namespaces/<filter_hash>/refs/heads/main`
with `show-ref --verify`. Require the expected object ID. Pass that one pinned
commit, with replacement objects disabled, to `git pack-objects --revs --stdout`.
Never enumerate source refs, export `refs/facets-meta/*`, use `--mirror`, borrow
the object directory or push directly from `facets.git`.

The engine constructs the filtered commit graph. An alternate into `main.git`
allows object lookup but contributes no additional traversal root. Packing the
reachable closure without thin bases and running `index-pack --stdin --strict`
in an empty template-free bare repository makes the graph self-contained. Install
only `refs/heads/main`. The network process can negotiate only objects physically
present there. The integration test checks the actual native projection, metadata,
alternates, reachable IDs and direct object lookup in the export and local remote.
Temporary storage is dropped on return or cancellation.

## Publication and revocation

For a new target reserve `<prefix>-g1`. Record the created provider ID and filter
before sending content. Revoke the implicit token returned by repository creation.
Check the stored provider ID on reuse and before cleanup. Never adopt an unknown
repository on conflict. A crash between remote creation and recording its ID can
leave an empty repository for operator cleanup. The reserved number is skipped.

With an unchanged filter and tip, advance only the observed source checkpoint.
A changed tip uses the explicit `refs/heads/main:refs/heads/main` refspec.
Standard Git negotiation transfers the incremental objects and refuses a
non-fast-forward. The source projection is deterministic, so an acknowledged
push whose checkpoint failed can be repeated safely. A diverged destination
requires investigation. No force option is used.

A changed filter takes precedence even if the visible commit ID is unchanged.
Cloudflare does not guarantee force pushes or timely garbage collection. An
orphaned SHA-1 could remain readable through `GET /blob/:hash`. Repository
deletion returns `202 Accepted` asynchronously. Use this sequence for both
grants and revocations.

1. List **all pages** of active tokens and revoke them on the old repository
   before provisioning. A failed replacement must not leave the old tokens live.
2. Create the next generation, normally `<prefix>-g<N+1>`. Reuse a recorded
   staging repository only for the identical filter and provider ID. Retire a
   stale staging generation before trying another.
3. Push the full rewritten projection to the fresh repository. Atomically update
   generation, active name and ID, filter, facet tip and main head, saving the
   previous name and ID for durable cleanup.
4. Enumerate and revoke old tokens again, request DELETE and accept 202 or
   already absent (404). Retry incomplete cleanup before further publication.
   An absent machine binding, disabled source, empty view or target deletion
   retires all generations without exporting. A deleted source leaves a cleanup
   row with a null repository ID until the worker removes it.

## Credentials and limits

Use an account token with **Artifacts > Edit** and required read access. Encrypt
with AES-256-GCM using a random 96-bit nonce, a 128-bit tag and authenticated
binding fields (machine, service, account, namespace, prefix). REST calls use
`https://api.cloudflare.com/client/v4/accounts/:account/artifacts/namespaces/:ns`.
POST `/tokens` with the repo name, `scope: "write"` and TTL 180 seconds (V1
clamps to 60–3600). Pass the full plaintext, including the expiry suffix, only
to the signed gateway push. Best-effort revoke in a finally block. Git receives
`http.extraHeader=Authorization: Bearer <token>` via process environment. Never
write it to arguments, URLs, config, logs or errors. Suppress untrusted Git and
provider messages. See the [REST reference](https://developers.cloudflare.com/artifacts/api/rest-api/)
and [limits](https://developers.cloudflare.com/artifacts/platform/limits/).

V1 bounds the complete isolated pack at 64 MiB, checks its header against 50,000
objects, and measures uncompressed blob sizes against 32 MiB before transport.
This conservative preflight can reject a small delta over a large history. The
provider enforces actual wire size and cumulative repository quotas (Free 32 MiB,
Paid 1 GiB). A preflight pass cannot guarantee provider acceptance.

For larger initial or rotated exports, keep the generation unpublished. Walk
first-parent checkpoints oldest first, binary-search the next candidate, and
measure a trial pack of its reachable closure excluding the last acknowledged tip.
Include merge side histories in the measurement, retain protocol overhead margin
and validate cumulative quota. Push each checkpoint fast-forward, verify the remote
tip and persist the checkpoint with its filter and provider ID. Resume only on a
matching tip and filter. Retire on ACL drift. Fail if a single step or blob cannot
fit. Publish the pointer only after the final verified tip. This chunking strategy
is deferred in V1.

## Scheduling and recovery

`facet_sync_targets` is unique by repository and service name and reserves a
unique account/namespace/prefix. The production process polls every 30 seconds
when idle and drains one job at a time per replica. A short CTE claims one due
row via `FOR UPDATE SKIP LOCKED` with a five-minute UUID lease. No network I/O
occurs in a database transaction. Check the binding and at least 100 seconds
of remaining lease before push. Fence every transition by lease ID and expiry.
Success clears failures and schedules another check in two minutes. Failure
records only `cleanup` or `unavailable` and backs off from 30 seconds to 32
minutes. Staging and retiring IDs survive process loss. Monitor failed rows and
unresolved cleanup. Deleting a target requires a working provider credential.

## V2 inbound design (deferred)

Subscribe a Worker to `cf.artifacts.repo.pushed` through a Cloudflare Queue.
Authenticate delivery and deduplicate by account, namespace, repository ID and
event ID. Reject a retired generation, other refs or unrecognized old tips.
Ignore acknowledgements of our own exports. Resolve the current `mch_*` binding,
obtain a short-lived machine credential, fetch the exact new graph in quarantine
and submit it to the ordinary gateway receive and `replay.rs` pipeline. Recheck
current grants, the filter, base mapping and protected paths before the canonical
compare-and-swap. Conflicts go to a dead-letter queue for review. A successful
write triggers outbound reconciliation. Never trust a queue message as ACL proof.
