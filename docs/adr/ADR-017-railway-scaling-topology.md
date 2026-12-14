# ADR-017 — Railway scaling topology with reconstructible repository caches

## Status

Proposed for GitHub Issue [#119](https://github.com/gitfacet/gitfacet/issues/119), December 14,
2026. Stage 1 is the current deployment shape. This record fixes the conditions for its hardening
and the OpenTofu extension that enables Stage 2 without changing the Git data model or the
identity provider.

## Context

### Railway and the local reference repository

Production is 100% Railway. Hetzner VMs are excluded. Railway resources are managed by OpenTofu
through [`infra/modules/railway`](../../infra/modules/railway), with separate staging and
production roots. The physical constraint from #119 is decisive: a persistent Railway Volume can
be attached to only one replica of a service at a time. A gateway service with one attached Volume
therefore cannot be made highly available by increasing its replica count.

The local reference repository from #90 couples the topology to three storage areas. The Railway
Volume is encrypted at rest.

- `GITACL_REFERENCE_DIR=/cache/reference` contains one private bare repository per tenant and
  repository. The repository path is `<root>/<tenant-id>/<owner>/<repo>.git`, with the final
  component suffixed by `.git`. The implementation creates private directories with mode `0700`
  and validates the tenant and repository path before using it.
- `JOSH_POOL_CACHE_DIR=/cache/josh` contains the per-workspace JoshPool directories. The pool has
  its own idle-worker and disk cleanup lifecycle.
- `GITACL_STATE_DIR=/tmp/git-acl` is the image default for the temporary state directory in the
  SaaS image. `GatewayConfig::from_lookup` otherwise falls back to `std::env::temp_dir()/git-acl`.
  The directory is private and holds transient push work below `pushes/`. It is not a source of
  durable correctness.

The Docker image declares `/cache` as a Volume and creates these paths. The Railway module mounts
one Volume at `/cache` and supplies the two cache variables above. A retained Volume can shorten a
restart, but GitHub remains authoritative. Startup synchronization resets the cached reference to
GitHub, and loss of the Volume causes a rebuild before readiness. A write is considered successful
only after the upstream read-back, so a Volume backup is an operational convenience and never a
correctness dependency.

### Identity-provider independence

The routing and data plane use a tenant and repository key only. They do not use an issuer, a
subject, a token format, or a web identity-provider name. The current SaaS assembly obtains a
`TenantContext` from its resolver, where `TenantContext::cache_key()` is the `RepoKey` string
`<tenant-id>\0<repo>`. The repository is the normalized `owner/name` value. Every gateway cache and
counter that participates in this ADR keeps that `(tenant, repo)` boundary.

An identity provider can be removed, replaced, or changed in the web and OIDC layers without
changing the shard ring, the Volume layout, the reference repositories, or the counters. The
resolver still authenticates and authorizes a request before the gateway serves Git data. Its
implementation and its secrets are outside this ADR.

The current SaaS URL parser accepts the explicit form
`/<workspace>/gh/<owner>/<repo>.git` and the legacy `/<owner>/<repo>.git` form. The explicit form
provides a workspace routing hint. The legacy form is hashed on normalized `owner/repo`; the
resolved `TenantContext` remains the authoritative data key and keeps workspaces isolated even
when two workspaces expose the same upstream repository.

## Decision

### 1. Stage 1 remains one vertically scaled gateway

Stage 1 keeps one Railway `gateway` service and one persistent Volume mounted at `/cache`. It is
vertically scaled within the Railway plan, up to the 32 vCPU and 32 GB RAM ceiling recorded by
issue #119. There is no shared object store, Git alternate, or reference repository between
workspaces. Every `(tenant, repo)` has its own reference path, write lock, and counters, while `JoshPool`
isolates its local cache directory and worker lifecycle per tenant (`<JOSH_POOL_CACHE_DIR>/<tenant-id>`,
shared across repositories of the same workspace and never across workspaces).

The current OpenTofu and code inventory is as follows.

| Area | Current verified behavior |
|---|---|
| Railway resources | `railway_database.postgres`, `railway_volume.josh_cache`, `railway_service.web`, and `railway_service.gateway` are declared in `infra/modules/railway/main.tf`. The gateway health check is `/ready`, its public port is `8080`, its CDN is disabled, and its restart policy is `ON_FAILURE`. |
| Volume | `josh_cache_size_mb` defaults to `20000`, `josh_cache_volume_name` defaults to `josh-cache`, and `usage_alerts` is exactly `[80, 95, 100]`. The staging root overrides the name to `josh-cache-staging`; production keeps the module default. The mount is `{ "/cache" = railway_volume.josh_cache.name }`. |
| Gateway memory | `gateway_memory_bytes` is nullable and defaults to `null`. A non-null value becomes Railway `deploy.limit_override.memory_bytes`. No CPU limit is declared by this module. |
| Cache variables | The module sets `JOSH_POOL_CACHE_DIR=/cache/josh` and `GITACL_REFERENCE_DIR=/cache/reference`. `dist/Dockerfile.saas` sets the same defaults and `GITACL_STATE_DIR=/tmp/git-acl`. |
| Josh pool | OpenTofu supplies `JOSH_POOL_MAX_WORKERS` from `josh_pool_max_workers`, whose module default is `4`. The code accepts `1..=64`. The image default is `4`, while the reusable `PoolConfig` default is `1`. The pool uses `JOSH_POOL_IDLE_SECS=600`, a 64-port range beginning at `JOSH_POOL_BASE_PORT=18000`, disk thresholds 80/60/95, a 30-second spawn timeout, a 20-second acquire timeout, and a 10-second stop grace period. |
| Reference repository | `reference_root()` selects `GITACL_REFERENCE_DIR` and otherwise falls back to `<state_dir>/reference`. `ReferenceRepository` validates the tenant and repository, keeps a per-repository write lock, and maintains the bare repository with `reflog expire`, `repack -Ad`, and `prune --expire=1.hour.ago`. Maintenance is due every 60 minutes. |
| Capacity | `repository_usage()` measures files and bytes below the reference root and `state_dir/acl`. The default required disk is `2 * repository_size + 2 GiB`. The default memory admission requirement is 64 MiB. `GITACL_CAPACITY_REQUIRED_BYTES`, `GITACL_CAPACITY_AVAILABLE_BYTES`, `GITACL_CAPACITY_MEMORY_REQUIRED_BYTES`, and `GITACL_CAPACITY_MEMORY_AVAILABLE_BYTES` can override the measurements. A shortage returns the fixed capacity response for the affected repository. |
| Envelope | Non-blocking warning thresholds checked by `envelope_notice()` and `/status` are `2 GiB` packed bytes, `200,000` files, `200` identities, `500` grants, and `> 6` pushes per minute per repository (`ALERT envelope` plus a push notice; traffic stays served). By contrast, `clients: 0` against `clients_limit: 100` in `/status` is a status-display placeholder only (neither computed nor enforced per repository). Real admission-enforced caps in `limits.rs` are the instance-wide connection limit `GITACL_MAX_CONNECTIONS` (default `150`, immediate HTTP 503 beyond it), the concurrent push permit limit `GITACL_MAX_CONCURRENT_PUSHES` (current default `2` process-wide, immediate HTTP 503 with `Retry-After: 15`, planned to move to `8` per repository in #90 R3), and the per-identity push rate limit `GITACL_PUSHES_PER_MINUTE` (default `6` pushes per minute per identity). `GITACL_ENVELOPE_PACKED_BYTES`, `GITACL_ENVELOPE_FILES`, `GITACL_ENVELOPE_PACKED_LIMIT`, `GITACL_ENVELOPE_FILES_LIMIT`, and `GITACL_ENVELOPE_EXCEEDED` feed the storage check. |
| Status and counters | `GET /status` is available only to a super-admin resolved for the repository. It reports repository, head, resource state, envelope state, `requests_in_flight`, `pushes_queued`, `checks_per_second`, and alerts. Its status limits display `identities_limit: 200`, `grants_limit: 500`, `pushes_per_minute_limit: 6`, and the uncomputed display-only `clients: 0` / `clients_limit: 100` pair. |
| Git streaming | The gateway forwards Josh response bodies with `bytes_stream()` and `Body::from_stream`. Its upload-pack request parser caps the decoded request at `32 << 20` bytes. The edge must preserve duplex streaming and must not buffer a 100 MB Git request. |

### 2. Stage 1 hardening precedes horizontal scaling

The following work is required before a shard is added.

1. **Evict both cache families under pressure.** JoshPool already evicts idle Josh workers and
   cleans `/cache/josh` between its high, low, and critical disk thresholds. The reference
   repository is outside that LRU scope. Add a tenant-and-repository LRU for
   `/cache/reference`, recording last use and refusing eviction while a read, write, sync, or
   maintenance lock is held. Eviction removes only rebuildable cache objects. It never removes
   pushed upstream state and never crosses a tenant directory.
2. **Refresh from a GitHub `push` webhook.** The current reference path refreshes on gateway
   synchronization and head checks. It has no webhook-driven incremental fetch queue. Add a
   webhook event keyed by the normalized `(tenant, repo)` pair. The worker calls the existing
   incremental synchronization path, serializes it with the repository write lock, and treats a
   missing or invalid cache as a full rebuild. A webhook is an optimization. A request-time head
   check remains authoritative.
3. **Enforce per-tenant disk quotas.** The current capacity check is per repository and the
   Volume alert is global. Add a quota accounting layer aggregating usage per tenant with refusals
   scoped to the affected tenant only: key `/cache/reference` by `RepoKey` (`<tenant-id>\0<repo>`)
   and `/cache/josh` by tenant (`<tenant-id>`, matching `JoshPool`'s `<cache_dir>/<tenant-id>`
   directory layout), without ever sharing object stores or alternates across workspaces.
4. **Keep backup and reconstruction outside correctness.** A backup or snapshot may run from the
   Volume, but a failed backup cannot block Git traffic. A lost, corrupt, or drained Volume must
   be reconstructible from GitHub, followed by strict reference synchronization and the normal
   `/ready` checks. The current infrastructure guide calls for enabling Volume backups manually,
   so an automated backup policy is still a hardening task.
5. **Expose scaling signals.** CPU, resident memory, Volume IOPS, cache bytes, active
   `(tenant, repo)` keys, Josh wait time, and Git stream errors must be exported per service and
   per normalized key. IOPS is not measured by the current module or gateway, so no current IOPS
   capacity is assumed here.

### 3. Quantified promotion criteria

The table separates facts already present in the repository from proposed operational gates. A
proposed gate is enabled only after the Stage 1 metrics exist and a staging load run validates it.
The disk thresholds and worker counts are current defaults. CPU, RAM, and IOPS percentages are
promotion gates, not claims about a current Railway measurement.

| Signal | Current verified baseline | Stage 2 promotion gate |
|---|---|---|
| CPU | The module has no CPU override. Issue #119 records a 32 vCPU Railway ceiling. | Promote when CPU reaches 80% of the allocated gateway plan during one 60-second measurement interval and the Git latency budget is breached, or when the plan ceiling is reached. |
| RAM | `gateway_memory_bytes` is optional. Issue #119 records a 32 GB Railway ceiling. Gateway admission requires 64 MiB of available memory for a new repository. | Promote when resident memory reaches 80% of the allocated limit during one 60-second interval, when the 64 MiB admission check starts refusing new keys, or after an OOM restart. |
| Volume size | The module defaults to 20,000 MB and asks Railway for alerts at 80, 95, and 100%. JoshPool uses 80% high, 60% low, and 95% critical thresholds. | Start Stage 2 before 95% usage if Stage 1 eviction cannot return the Volume below 80%. A reading at or above 95% drains new keys and blocks activation until capacity is restored. |
| Volume IOPS | No IOPS value is declared or measured in the current IaC or gateway. | Promote when provider Volume IOPS reaches 80% of its measured ceiling during one 60-second interval while Git stream latency or Josh wait time breaches its budget. The metric must be added before this gate is actionable. |
| Tenants and repositories | There is no fixed repository count. OpenTofu currently supplies four Josh workers, the pool accepts at most 64 workers, and its local port span is 64. | Promote when all four currently provisioned workers are simultaneously busy and a new lease waits beyond the 20-second acquire timeout, when the 64-port span is exhausted, or when the Volume gate fires. For a different `JOSH_POOL_MAX_WORKERS`, use that configured value in the same rule. |
| Repository shape | The declared envelope is 2 GiB packed and 200,000 files. The design calibration repository measured 1.31 GiB and 155,000 files. | Route a tenant to Enterprise when its monorepo is at least 1 GiB, has more than 100,000 files, generates noisy traffic, or carries an isolation SLA. These are routing criteria, not a change to the current envelope. |
| Blast radius | One gateway service has one attachable Volume. A failure can affect every key on that service. | Keep one shard and one Volume as the maximum failure domain for the ring. Give an Enterprise tenant a separate service and Volume before it can consume the shared shard's CPU, RAM, IOPS, or drain budget. |

### 4. Stage 2a uses Railway shards

Stage 2a provisions `gateway-shard-1` through `gateway-shard-N` as independent OpenTofu
`railway_service` resources. Every shard receives the same gateway image and its own
`railway_volume` mounted at `/cache`. No Volume is attached to more than one service replica. The
paths, permissions, reference synchronization, Josh authentication, and cache isolation from
Stage 1 are unchanged inside each shard.

A small deterministic router sits in front of `git.gitfacet.com`. It maintains a versioned ring and
uses rendezvous hashing, also called HRW hashing, over the normalized route key.

- For `/<workspace>/gh/<owner>/<repo>.git`, the route key is
  `<workspace>/<owner>/<repo>` after lowercase normalization and path validation.
- For the legacy `/<owner>/<repo>.git` form, the route key is `<owner>/<repo>`. This keeps the
  legacy URL stable while the gateway resolves the actual tenant. The internal authoritative key
  remains `RepoKey`, which is `<tenant-id>\0<owner>/<repo>`.

The router's route table contains shard endpoints and the ring version. An Enterprise route is
looked up first. All remaining keys use HRW hashing. The router must either stream request and
response bodies natively or run on an edge plan that supports duplex streaming. It must not collect
100 MB Git bodies in a Worker or proxy. Furthermore, the router and edge MUST never cache Git
responses (`upload-pack`, `receive-pack`, ref advertisements, discovery documents, or auth
responses), preserving the `Cache-Control: private, no-store` headers emitted by `no_store()` in
`server/crates/gateway/src/proxy.rs` and matching the `cdn = { enabled = false }` guarantee in
`infra/modules/railway/main.tf`. The current `infra/README.md` keeps Git domains DNS-only
because the Cloudflare Free proxy has a 100 MB request-body limit. That DNS-only rule remains the
safe default for `upload-pack` and `receive-pack`.

Adding a shard follows a warm-rebuild and drain sequence.

1. OpenTofu creates the service and its Volume, then waits for `/ready`.
2. The router publishes a new ring version with the shard included. HRW moves only the keys whose
   winning shard changes.
3. The moved shard rebuilds or incrementally synchronizes each reference repository from GitHub
   on first use. A warm-rebuild worker may prefetch keys from webhook history, but it cannot mark a
   key ready before the normal synchronization and rules checks succeed.
4. Removing a shard first publishes a ring without it, stops new assignments, and drains existing
   streams. The gateway's `GITACL_DRAIN_SECS` default is 30 seconds. The old service remains
   until the router and health checks confirm that no stream is using it.

Because `/cache` contains reconstructible caches and upstream writes are read back, a moved key
cannot lose Git correctness. The trade-off is extra GitHub traffic and cold-start latency during a
rebalance.

### 5. Stage 2b uses dedicated Enterprise services

For a qualifying tenant, OpenTofu instantiates `gateway-<tenant>` and a dedicated Volume mounted
at `/cache`. The service uses the same gateway image and the same IdP-agnostic `(tenant, repo)`
keying. The router's explicit Enterprise table is evaluated before the HRW ring. The dedicated
service has separate CPU, RAM, Volume IOPS, readiness, drain, and failure domains. A noisy or
oversized tenant therefore cannot evict another tenant's reference repository or consume its Josh
workers.

Enterprise routing is explicit and versioned. Removing an Enterprise assignment is a drain and
warm-rebuild operation back into the ring. The assignment does not change authorization, the
workspace key, or the upstream repository.

### 6. Risks, trade-offs, and reversibility

The main risks are hot-key skew in the ring, cold-start pressure on GitHub during a rebalance, a
stale router version, and a non-streaming edge. A shard can also fail while its Volume remains
healthy, or a Volume can be lost while the gateway is healthy. These cases are handled as cache
failures. The key is rebuilt from GitHub and the gateway waits for its existing readiness and
head-check rules. No stale cache is promoted as authoritative.

A Stage 2 rollout is reversible while the singleton service is retained. Revert the router ring to
the previous version, stop assigning new keys to the shard or Enterprise service, and drain active
streams using `GITACL_DRAIN_SECS`. The singleton remains the fallback until health checks confirm
that all moved keys can be served there. A rollback is accepted only when the old gateway is ready,
the route table points to it, and no active stream still depends on the removed endpoint. Because
Volumes contain reconstructible caches and upstream writes are confirmed by read-back, deleting a
new shard Volume after a successful drain does not delete Git history.

### 7. OpenTofu migration is incremental

The module evolves without changing the existing staging or production roots by following these
steps.

1. Keep `railway_service.gateway`, `railway_volume.josh_cache`, the existing gateway domain
   outputs, and all current defaults intact when the new maps are empty. This leaves the current
   Stage 1 state addresses unchanged.
2. Add optional `gateway_shards` and `enterprise_gateways` maps to
   `infra/modules/railway/variables.tf`. Each entry describes a service name, Volume name,
   image, memory override, and tenant route keys. Validate names with the existing lowercase
   Railway volume-name rule. Add `railway_service.gateway_shard` and
   `railway_volume.gateway_shard_cache` with `for_each`, and equivalent Enterprise resources.
3. Add outputs for shard endpoints, Enterprise route entries, ring version, and the current
   gateway service IDs. Preserve `dns_records`, `public_urls`, `service_ids`, and
   `deployed_images` for callers that already consume them.
4. Add a small router module or an equivalent OpenTofu-managed edge declaration. It receives only
   the normalized route map and shard endpoints. The existing `infra/envs/staging/main.tf` and
   `infra/envs/prod/main.tf` continue to call the module with empty maps until a reviewed Stage 2
   rollout enables them. No auth or identity-provider module is changed.
5. During a rollout, create new services and Volumes first, validate `/ready`, then publish the
   router ring. Keep the singleton service until all moved keys are warm and drained. Only then
   remove a legacy service through a separate reviewed OpenTofu apply. No in-place Volume move is
   used.
6. If a future refactor must move an existing resource address, use an explicit OpenTofu
   `moved` block in the same change and require a plan showing no destroy for the singleton. The
   initial Stage 2 rollout avoids that risk by leaving the existing singleton addresses in place.

This sequence keeps the auth and web roots untouched. It also keeps the gateway's data plane
independent from the mechanism that proves the caller's identity.

## Consequences

- Stage 1 remains simple and fast to operate. Its restart and Volume failure domain are explicit,
  and vertical scaling ends at the Railway plan ceiling.
- Stage 1 hardening adds disk accounting and webhook work. The reference cache is evictable only
  when its repository lock is idle, and every evicted key pays a rebuild cost.
- Shards reduce blast radius and allow horizontal capacity while keeping every cache local. HRW
  limits movement when a shard changes, but moved keys still incur cold-start and GitHub traffic.
- Enterprise services give the strongest isolation and the highest resource cost. They also add
  explicit routing data that must be kept in sync with tenant lifecycle operations.
- A router becomes part of the Git data path. A broken ring, a non-streaming edge, edge response
  caching, or a stale Enterprise assignment can break or leak Git traffic even while every gateway
  is healthy. Health checks, ring versions, DNS-only Git routing, no-cache edge enforcement, and
  drain procedures are therefore release gates.
- The routing key contains no identity-provider material. Changing the web or OIDC provider does
  not move a cache key or require a Volume migration.

## Rejected alternatives

- **Hetzner VMs.** They violate the 100% Railway constraint and would create a second IaC and
  storage platform.
- **Multiple replicas sharing the Stage 1 Volume.** Railway's one-replica Volume attachment rule
  makes this unavailable.
- **A shared object store or Git alternates across tenants.** It would weaken the per-tenant
  isolation implemented by the reference path and `RepoKey` boundaries.
- **A router that buffers Git bodies or caches responses.** Buffering would conflict with Git HTTP
  streaming and the documented 100 MB Cloudflare Free proxy limit, while caching at the edge would
  violate per-caller ACL isolation and `Cache-Control: private, no-store` invariants.
- **Hashing on an identity, issuer, or token.** It would couple data placement to an IdP and would
  move a repository when the caller changes. The route key is workspace and repository only.
- **Making every tenant a dedicated service.** It maximizes isolation cost and multiplies Volumes
  before the measured CPU, RAM, IOPS, Volume, or blast-radius gates require it.

## References

- [GitHub Issue #119](https://github.com/gitfacet/gitfacet/issues/119)
- [ADR-016 — Multi-branch support](ADR-016-multi-branch.md)
- [OpenSpec #90 design](../../openspec/changes/add-local-reference-repository/design.md)
- [`infra/modules/railway/main.tf`](../../infra/modules/railway/main.tf)
- [`infra/modules/railway/variables.tf`](../../infra/modules/railway/variables.tf)
- [`infra/envs/staging/main.tf`](../../infra/envs/staging/main.tf)
- [`infra/envs/prod/main.tf`](../../infra/envs/prod/main.tf)
- [`infra/README.md`](../../infra/README.md)
- [`ReferenceRepository`](../../server/modules/reference-repository/src/lib.rs)
- [`proxy.rs`](../../server/crates/gateway/src/proxy.rs)
- [`gitfacet-saas`](../../server/crates/saas/src/main.rs)
- [`dist/Dockerfile.saas`](../../dist/Dockerfile.saas)
- [`dist/saas/README.md`](../../dist/saas/README.md)
