# Server observability

The gateway can export **performance telemetry** (spans and metrics) with OpenTelemetry, over
OTLP/HTTP (protobuf), to any receiver that speaks that protocol: a local OpenTelemetry Collector
or a hosted service. Export is **off by default**. The telemetry describes how a request went
(durations, sizes, counts, outcomes, which workspace and repository), never what it carried: no
file content, file name or path, branch or ref name, commit message, permission filter, request
path or query string, credential, e-mail address or user name.

Standard output logging is separate from telemetry and is sanitized. Sensitive identity values in
stdout use a per-process keyed HMAC `user_id`; filters, unknown repository paths, raw commit/tree
SHAs and upstream error excerpts are omitted. One line is a deliberate exception: the
[audit event](#audit-event) names the person behind each push, pull request merge and web commit.
OpenTelemetry export remains the separate mechanism for metrics and traces, with downstream alerting
built from those signals.

## Build boundary

OpenTelemetry is compiled only into the private `gitfacet-saas` image. The public `git-acl-gateway`
binary and `dist/Dockerfile` build the gateway without the `telemetry` Cargo feature. Their telemetry
API is a compile-time no-op, so public images do not contain an OTLP exporter or read `OTEL_*`
variables. The SaaS image enables the feature and uses the variables below.

## Enabling export

Four standard OpenTelemetry variables, read once at startup by the private SaaS gateway binary:

| Variable | Meaning |
|---|---|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Base URL of the OTLP/HTTP receiver; `/v1/traces` and `/v1/metrics` are appended. Unset or empty: telemetry disabled. Must be `https://`, or `http://` to a loopback address (`localhost`, `127.0.0.1`, `::1`), with no user name, password, query string or fragment (credentials go in the headers variable). |
| `OTEL_EXPORTER_OTLP_HEADERS` | `name=value,name2=value2`, sent with every export; values are URL-decoded (write a space as `%20`). This is where a hosted service's API key goes: **it is a secret**. Every entry must be a valid header name, `=`, and a non-empty value that decodes to a valid header value; a trailing comma is allowed, an empty entry is not. |
| `OTEL_TRACES_SAMPLER_ARG` | Fraction of requests whose spans are exported, a number from `0` to `1` written with a dot (`0.25`); unset or empty means `1`. Decided from the random trace id (OpenTelemetry's trace-id ratio sampler), never from the request's duration or content. Metrics always count every request. |
| `OTEL_EXPORTER_OTLP_COMPRESSION` | `gzip` or `none` (case-insensitive); unset or empty means `none`. `gzip` compresses each export (built in, no extra library). |

Example (Grafana Cloud; the endpoint and token come from the stack's "OpenTelemetry" page):

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=https://otlp-gateway-prod-eu-west-2.grafana.net/otlp
OTEL_EXPORTER_OTLP_HEADERS=Authorization=Basic%20<base64 of instance-id:token>
OTEL_TRACES_SAMPLER_ARG=0.25
```

The exporter library also reads the per-signal variants `OTEL_EXPORTER_OTLP_TRACES_HEADERS`,
`OTEL_EXPORTER_OTLP_METRICS_HEADERS`, `OTEL_EXPORTER_OTLP_TRACES_COMPRESSION` and
`OTEL_EXPORTER_OTLP_METRICS_COMPRESSION`; the gateway checks them with the same rules as the
generic ones (a per-signal compression wins over the generic one). Other `OTEL_*` variables are
not part of the supported interface: signal-specific endpoints, `OTEL_SERVICE_NAME` and
`OTEL_RESOURCE_ATTRIBUTES` are ignored, the resource is fixed (below).

### Invalid settings

**Any invalid telemetry setting disables telemetry and says why once, at startup, in one
warning line. It never stops the gateway, and never falls back to a more expensive or more
talkative setting** (an unreadable sampling ratio does not become `1`, an unknown compression does
not become "no compression"). The line names the variable and, for headers, the position of the
first bad entry (`OTEL_EXPORTER_OTLP_HEADERS: entry 2 is malformed …`); it never prints a value,
a header name, or the endpoint.

### When the endpoint is unset

Nothing is built: no exporter, no HTTP client, no background thread or task, no connection, and
the telemetry middleware is not installed (no span, no body wrapper). Per instrumented phase, the
request path does one task-local lookup that finds nothing (plus one clock read for the three
probes inside the core and identity crates). Measured: **about 25 ns per phase** for the two kinds
of no-op call together (see [Overhead](#overhead)).

### Delivery

- Spans go through OpenTelemetry's batch span processor: at most 2,048 spans waiting for export
  (counted from the end of a span to the end of its export), exported every 5 s in batches of up
  to 512 by a dedicated thread. Beyond 2,048, new spans are **dropped**; a request never waits on
  export.
- Metrics are aggregated in memory and exported every 60 s by the periodic metric reader
  (cumulative temporality, the SDK default).
- Each export is one HTTP POST with a 10 s timeout, sent with the gateway's existing `reqwest` and
  `rustls` client stack (no second TLS library), no redirects followed, receiver responses read up
  to 64 KiB.
- On SIGTERM/SIGINT, after in-flight requests have drained, pending spans and metrics are flushed
  under **one 5 s deadline for both**. When it passes, the gateway stops waiting and goes on with
  its shutdown; the flush runs on a detached thread that the process does not wait for when it
  exits. Telemetry therefore adds at most 5 s to a shutdown, even if the receiver never answers.
- **Lost telemetry is logged**, at most one warning line per minute for each signal (`traces`,
  `metrics`) and problem: `status_4xx` (often a refused API key), `status_5xx`, `status_other`,
  `timeout`, `connect`, `transport`, and `queue_full` (spans dropped because 2,048 were already
  waiting). Each line carries only those fixed values and the number of occurrences not logged
  since the previous line: no endpoint, header, or error text from the libraries (which could
  embed them).
- No incoming trace context (`traceparent` header) is read: every request starts a new trace.

## What is exported

### Resource (attached to everything)

| Attribute | Value |
|---|---|
| `service.name` | `gitfacet-gateway` |
| `service.version` | crate version |

### Spans

One root span per request, `gateway.request` (kind server), and one child span per phase that
ran. `/ready` is only counted (no span, no duration); like `/healthz`, it is outside the
concurrency limit. `/healthz` is also outside telemetry: it is neither traced nor counted.

Root span attributes:

| Attribute | Values |
|---|---|
| `operation` | `advertise`, `upload`, `receive_advertise`, `receive_pack`, `discovery`, `not_found` (see below) |
| `outcome` | How the request ended. From the status: `ok` (1xx–3xx), `refused` (4xx), `error` (5xx); a push whose error is reported in the Git status after keepalive packets keeps the outcome of that error's status (`error` or `refused`) while its status class is `2xx`; a response body that did not reach its end overrides it: `aborted` (body dropped before its end, client gone) or `error` (stream failed). `aborted` also covers a request cancelled before any response (no status attributes then). |
| `http.status_class` | `1xx` … `5xx` |
| `http.response.status_code` | integer |
| `bytes_in` | request body bytes read (integer) |
| `bytes_out` | response body bytes sent (integer) |
| `stream.end` | `completed`, `dropped` (body or handler dropped before the end: client gone), `error` (upstream stream failed); `outcome` already reflects it |
| `gitfacet.tenant.id` | workspace id: `default` in single-tenant mode, a UUID in SaaS; only once the repository is resolved |
| `gitfacet.repo` | upstream repository `owner/name`; only once resolved |

`gitfacet.repo` is the only repository identifier the gateway has: there is no internal or
numeric repository id in `TenantContext`. It is emitted on spans only, never as a metric
attribute, and nothing below repository level (no branch, ref, path) is attached anywhere. It is
the upstream repository a caller was *authorized* to reach: an unknown or forbidden repository
path is never recorded.

`operation` follows the Git Smart HTTP protocol, not the HTTP method:

| `operation` | Request |
|---|---|
| `advertise` | `GET …/info/refs?service=git-upload-pack` (first request of clone, fetch, `ls-remote`) |
| `upload` | `POST …/git-upload-pack` (the objects of a clone or fetch) |
| `receive_advertise` | `GET …/info/refs?service=git-receive-pack` (first request of a push) |
| `receive_pack` | `POST …/git-receive-pack` (the push) |
| `probe` | `GET` or `HEAD /`, and `/ready` (metrics counter only) |
| `discovery` | `/.well-known/oauth-protected-resource` |
| `not_found` | anything else: answered 404, or 414 when the URI is too long |

The operation comes from the route alone. A too-long URI on a valid Git route keeps that route's
operation (`advertise`, `upload`, …) with `outcome=refused` and status class `4xx`.

Child spans; each has `phase` (same as its name) and `outcome` (`ok`, `refused`, `error`, or
`aborted` for an interrupted response stream):

| Span | Measures | Extra attribute |
|---|---|---|
| `gateway.queue` | waiting for a slot of the global concurrency limit (`GITACL_MAX_CONNECTIONS`), from arrival to admission | |
| `gateway.authenticate` | `IdentityProvider::identify` | |
| `identity.verify` | OIDC token verification (`identity-oidc`) | `key_cache`: `hit`, `miss` (unknown key, refresh in cooldown), `refresh` (keys fetched from the issuer), `none` (token refused before any key lookup) |
| `tenant.resolve` | workspace and repository resolution | |
| `josh.lease` | josh instance lease | |
| `directory.person` | mapping the identity to a name of `.org/users.yaml` | |
| `upstream.head` | reading the branch tip through josh | |
| `acl.rules` | `AclStore::rules_at` | `cache`: `hit`, `miss` |
| `acl.view` | `AclStore::view_at` (filter and history bounds of one identity) | `cache`: `hit`, `miss` |
| `acl.filter` | `App::filter_at`: permission resolution and compilation | |
| `josh.advertisement` | pinned advertisement read from josh | |
| `request.body` | reading the client's request body | |
| `josh.upload` | upload-pack request to josh, until josh's response headers | |
| `push.receive` | the whole `POST git-receive-pack` handling; for a push answered with keepalive packets, until its final status is sent (or `aborted` if the response is dropped first) | |
| `push.run` | push validation and upstream write (recorded from the processing task when keepalives are sent) | |
| `push.replay` | replay of the pushed commits onto the full tree | |
| `response.stream` | sending the response body, from the handler's return to the last byte (or drop) | |

`identity.verify`, `acl.rules` and `acl.view` are reported by the core and identity crates through
`gitacl_core::observe` (below) and always carry `outcome=ok`: their result shows on the enclosing
span (`gateway.authenticate`, `acl.filter`, `directory.person`). `identity.verify` exists only with
the OIDC identity module.

That is 17 phases. Phases nest in time (for example `acl.rules` inside `acl.view` inside
`acl.filter`); all child spans are attached to the request span.

### Metrics

| Metric | Type | Unit | Attributes |
|---|---|---|---|
| `gitfacet.gateway.requests` | counter | requests | `operation`, `outcome`, `http.status_class` (absent when the request was cancelled before any response) |
| `gitfacet.gateway.request.duration` | histogram | s | `operation`, `outcome`, `http.status_class` (not recorded for probes) |
| `gitfacet.gateway.phase.duration` | histogram | s | `phase`, `outcome`, plus `cache` or `key_cache` for the three phases above |
| `gitfacet.gateway.bytes` | counter | By | `operation`, `direction` (`in`, `out`) |
| `gitfacet.gateway.body.size` | histogram | By | `operation`, `direction` |
| `gitfacet.gateway.requests.active` | up-down counter | requests | `operation` (includes waiting for a slot and response streaming) |
| `process.memory.usage` | gauge | By | none; resident memory, Linux only (read from `/proc/self/status` at each export) |
| `gitfacet.facet.maintenance.runs_total` | observable counter | successful maintenance passes | none |
| `gitfacet.facet.maintenance.deferred_readers_total` | observable counter | waits for readers | none |
| `gitfacet.facet.maintenance.deferred_writer_total` | observable counter | waits for a writer lock | none |
| `gitfacet.facet.maintenance.failed_total` | observable counter | failed maintenance passes | none |
| `gitfacet.facet.maintenance.timed_out_total` | observable counter | Git command timeouts | none |
| `gitfacet.facet.maintenance.cancelled_total` | observable counter | cancelled maintenance passes | none |
| `gitfacet.facet.maintenance.skipped_total` | observable counter | passes skipped for disk space | none |

Maintenance counters accumulate for the lifetime of the engine. Each reader or writer
deferral counts once per wait window. A pass can defer and later succeed. Command
timeouts also count as failures. Cancellation during a wait or a Git command counts
only as a cancellation. A commit-graph error produces a warning and leaves the outcome
of the pass unchanged. Below-threshold checks do not increment the counters.

The scheduler logs `facet maintenance completed`, `deferred`, `skipped` or `failed`
with a hashed repository identifier, the reason, active reader count, pack and loose
object counts before and after the pass, and the cumulative counters. `slices` counts
the packs written from loose objects. `duration_ms` includes waiting, while
`exclusive_ms` is the longest time the pass held the writer lock without a break.
Repository identifiers and reasons appear only in logs.

Request duration starts when the request arrives, **before** it waits for a slot of the
concurrency limit, and ends with the **last byte of the response**, not when headers are ready:
the response body is wrapped in a counting body that ends the request when the stream finishes,
fails or is dropped. A broken download is therefore never counted as a success: its `outcome` is
`aborted` or `error` (this reuses the `outcome` attribute instead of adding a `stream.end` metric
attribute, so it adds no series). Byte counts are sums of chunk lengths; bodies are never decoded
or inspected for telemetry.

Every metric attribute has a fixed, short list of values, so the number of series is bounded.
Worst case, if every combination occurred:

| Metric | Combinations |
|---|---|
| `requests` | 7 operations × 4 outcomes × 5 status classes, plus 7 without class = 147 |
| `request.duration` | 6 operations (no probes) × 4 × 5 = 120 histograms |
| `phase.duration` | (14 phases + 4 `key_cache` values + 2 × 2 `cache` values) × 4 outcomes = 88 histograms |
| `bytes`, `body.size` | 6 operations × 2 directions = 12 each |
| `requests.active` | 7 |
| `process.memory.usage` | 1 |
| `gitfacet.facet.maintenance.*` | 1 series per counter × 7 counters = 7 |

That is **394 series** as OpenTelemetry counts them. A Prometheus-style backend such as Grafana
Cloud stores each histogram as one series per bucket plus a sum and a count (17 for durations, 13
for sizes), which gives **3,866 series** at most, under the free tier's 10,000. A real deployment
uses a fraction of these combinations.

### Example

One `git ls-remote` against a local gateway (two requests: git first asks without credentials and
gets 401, then retries). Output of `telemetry_example_ls_remote` (below), as decoded by a local
OTLP receiver from the protobuf it received:

```text
receiver: 2 POSTs, 8965 bytes, 2 with an authorization header
resource: service.version=0.1.0 service.name=gitfacet-gateway
span gateway.queue           0.090 ms phase=gateway.queue outcome=ok
span response.stream         0.151 ms phase=response.stream outcome=ok
span gateway.request         0.362 ms operation=advertise outcome=refused http.status_class=4xx http.response.status_code=401 bytes_in=0 bytes_out=24 stream.end=completed
span gateway.queue           0.010 ms phase=gateway.queue outcome=ok
span gateway.authenticate    0.002 ms phase=gateway.authenticate outcome=ok
span tenant.resolve          0.001 ms phase=tenant.resolve outcome=ok
span josh.lease              0.002 ms phase=josh.lease outcome=ok
span upstream.head           0.001 ms phase=upstream.head outcome=ok
span acl.rules               2.606 ms phase=acl.rules outcome=ok cache=miss
span directory.person        2.770 ms phase=directory.person outcome=ok
span upstream.head           0.001 ms phase=upstream.head outcome=ok
span acl.rules               0.002 ms phase=acl.rules outcome=ok cache=hit
span acl.view                0.104 ms phase=acl.view outcome=ok cache=miss
span acl.filter              0.130 ms phase=acl.filter outcome=ok
span josh.advertisement      0.507 ms phase=josh.advertisement outcome=ok
span response.stream         0.015 ms phase=response.stream outcome=ok
span gateway.request         3.619 ms operation=advertise gitfacet.tenant.id=default gitfacet.repo=private/depot outcome=ok http.status_class=2xx http.response.status_code=200 bytes_in=0 bytes_out=247 stream.end=completed
metric gitfacet.gateway.requests operation=advertise outcome=refused http.status_class=4xx value=1
metric gitfacet.gateway.requests operation=advertise outcome=ok http.status_class=2xx value=1
metric gitfacet.gateway.phase.duration outcome=ok phase=gateway.queue count=2 sum=9.95e-05
metric gitfacet.gateway.phase.duration cache=miss outcome=ok phase=acl.rules count=1 sum=0.002606
metric gitfacet.gateway.bytes operation=advertise direction=out value=271
metric gitfacet.gateway.requests.active operation=advertise value=0
… (one line per series; durations from the test fixture's fake josh, not a real deployment)
```

## Limits

- **josh versus GitHub.** `josh.advertisement`, `josh.upload` and `upstream.head` measure the
  gateway waiting on josh-proxy. When josh has to fetch from GitHub, that time is inside these
  spans; it cannot be separated from josh's own work without instrumenting josh itself, so no
  separate "GitHub time" is reported.
- **Pushes.** `push.run` covers validation, `git` commands on the temporary repository and the
  write to josh; the upstream write is not a separate span.
- **Streaming of an upload-pack response** is mostly josh producing the pack while the gateway
  relays it: `response.stream` is the relay time, bounded below by josh's pack generation and
  the client's download speed.
- **`process.memory.usage`** only exists on Linux (the container image).
- With `OTEL_TRACES_SAMPLER_ARG < 1`, phase spans are sampled with their request; phase and
  request **metrics** still count every request.
- `gateway.queue` measures the wait for the gateway's own concurrency limit only; a wait in the
  operating system's connection backlog or in a load balancer in front is not visible.

## Privacy boundary: why it is hard to break

1. **One module.** All telemetry is produced by `server/crates/gateway/src/telemetry.rs`. Its
   functions accept only closed enums (`Operation`, `Phase`, `PhaseOutcome`), numbers, HTTP
   status codes and `RepoIds`, which keeps a workspace id and an `owner/name`. No function takes
   a `&str`, a `String` or a `Display` value, so recording a path, a header or a ref name requires
   changing that module, which is the reviewed allowlist documented here. What the types enforce
   about `RepoIds`: only code of the gateway crate can build one (it is crate-private), and only
   from a `TenantContext`. What they do not enforce: `TenantContext`'s fields are public, so
   gateway code could build a context from any text; that `RepoIds` comes from a *successful*
   resolution rests on its single call site in `App::handle`, reviewed with the module.
2. **Core and identity crates do not depend on OpenTelemetry.** They report timings through
   `gitacl_core::observe`, whose only payload is a closed enum (`Probe`) and two instants. The
   gateway installs an observer per request (a task-local); outside it, probes are no-ops.
3. **Logs are never exported.** The generic `tracing` log stream is not bridged to OTLP, and
   must remain separate from telemetry. Standard output is sanitized independently (below). The telemetry module's own log
   lines are built from fixed text, numbers, and the names of configuration variables: whether
   export is enabled (with the sampling ratio and compression), why a setting was refused, the
   flush deadline, and lost telemetry (see [Delivery](#delivery)). They never contain a header
   name or value, the endpoint, or an error message from a library.
4. **Fixed resource.** The resource is built without environment detectors, so
   `OTEL_RESOURCE_ATTRIBUTES` cannot add host names or other fields.
5. **No incoming trace context** is read, so a client cannot inject attributes or baggage.
6. **A canary test that can fail.** `telemetry_canary_never_leaves_the_process`
   (`server/crates/gateway/src/proxy.rs`) serves the gateway over real HTTP with in-memory
   OpenTelemetry exporters (spans and metrics) and a `tracing` layer capturing every field logged
   by the telemetry module. It sends requests that carry a marker in: the path and query string;
   the Basic user and token; every field of the identity the gateway holds (name, subject,
   issuer and e-mail of OIDC-like identities; there is no display name); the pushed ref name; the
   commit message; the permission file names (hence the view filter); and the response content.
   It then asserts that no exported byte contains the marker **or any encoded form of a
   credential sent** (the exact `Authorization` header value and its base64 text, which do not
   contain the marker themselves), and that the expected spans and metrics are present, so the
   test cannot pass vacuously. It was checked with four temporary mutations, each making it fail
   and removed afterwards: recording the request path; the raw `Authorization` header as the span
   status ("spans contain an encoded credential (Basic …)"); the identity's e-mail as the span
   status, and its subject as a span attribute ("spans contain the canary marker").

## Existing log lines

Standard output logs across the gateway, core, OIDC identity, and SaaS tenant modules are sanitized
independently of telemetry. Sensitive identity values are represented by per-process keyed HMAC
identifiers (`user_id`, `sub_id`, 16 lowercase hexadecimal characters via `gitacl_core::log_id`). The
key is regenerated on every process start, so values are stable only within one process. Repository
paths, branch names, filters, raw commit/tree SHAs, and upstream response bodies or error text are
not logged in those runtime modules (checked by `stdout_logs_never_leak_sensitive_markers` in
`server/crates/gateway/src/proxy.rs`), except in the [audit event](#audit-event). OpenTelemetry export
remains the separate mechanism for metrics and traces, and downstream alerting should use those
exported signals.

| Location | Content |
|---|---|
| `main.rs`, startup probes and wiring | fixed `error_kind` tags (`upstream_probe_unavailable`, `rules_unavailable`) and module kinds; no repository paths, branch names, commit SHAs or parse errors |
| `proxy.rs`, `advertise` and `upload` | filter text and raw commit or repository details are omitted; `filter_len` and a filter digest remain where useful |
| `proxy.rs`, `handle`, "authenticated request" / "unknown repository or access denied" | keyed `user_id` (plus optional `secret_id` for service accounts) without usernames or repository paths |
| `proxy.rs`, `person`, `upstream_read_denied`, and `push.rs` | keyed `user_id` without usernames, `sub`, or repository paths |
| `proxy.rs` and `push.rs` | raw commit/tree SHAs, branch tips and paths are omitted |
| `proxy.rs`, upstream rejection lines | only fixed error kinds and HTTP status codes are logged |
| `push.rs`, upstream write, token eviction and validation failures | only fixed `error_kind`, `tenant`, refusal codes and booleans are logged |
| `audit.rs`, target `gitfacet::audit` | the [audit event](#audit-event): person, subject, repository and upstream heads in clear; no e-mail field, path, branch name, tag name or message |
| `core/src/acl_store.rs` | tenant, file counts, limits and fixed alert messages remain; commit/tree details and parse errors are omitted |
| `modules/identity-oidc/src/lib.rs` | startup warns with `error_kind = "oidc_issuer_unreachable"`; token verification logs keyed `user_id` and `sub_id` without raw names, subjects or e-mail domains |
| `modules/tenant-saas/src/lib.rs` | control-plane retries/errors and upstream token eviction log fixed `error_kind` / `tenant` without repository paths or HTTP transport details |

### Audit event

The gateway rewrites the `author` and `committer` of pushed commits, and the `tagger` of pushed annotated
tags, with the authenticated identity
([how](../openspec/specs/controle-push/spec.md)). It also records who wrote in one line per write, with
the tracing target `gitfacet::audit` and the fixed message `repository write`. That second record covers
what the commits cannot show: refused pushes, branch deletions, every tag creation, move and deletion,
and who fast-forwarded a branch to commits that were already upstream. It is separate from the workspace audit log
([ADR-032](adr/ADR-032-scoped-webhooks-and-audit-log.md)), which lists actions taken in the web app.
Commits made from the web app and onboarding commits, which the gateway writes itself, follow the same
two rules. The pseudonyms of the other lines cannot be resolved after a restart, which is why this event names the
person.

| Field | Content |
|---|---|
| `operation` | `push` for a branch, `tag_push` for a tag, `merge` for a pull request merge, `commit` for a commit made from the web app, `onboarding` for the commit that creates the directory or adds the caller to it |
| `result` | `merged`, `refused` or `pending` for a merge; `accepted`, `refused` or `unknown` for the other operations |
| `person` | the person's name in the repository directory (`.org/`), absent when the directory does not know them, or when a web write is refused before the directory is read. For an accepted `onboarding`, the name that commit adds |
| `subject` | the stable subject given by the identity provider. Some OIDC issuers put an e-mail address there; Clerk and Google do not. Empty when a fixed-repository deployment creates its empty directory, which no signed-in person requests |
| `tenant`, `repo` | the tenant id, and the upstream repository as `owner/name` |
| `default_branch` | whether the target is the default branch; absent for a tag, and when the push is refused before its target is read |
| `head_before`, `head_after` | upstream commits, when known (all zeros when a branch or tag is created or deleted). For an annotated tag, the id of the upstream tag object. `head_after` is present only for a confirmed write |
| `refusal_codes` | codes only, for example `unauthorized` |

`unknown` and `pending` mean that the upstream did not confirm the write: it may or may not have landed.
A request that ends before a verdict (gateway saturated, body unreadable, upstream unavailable before the
write, internal error) gives no audit event.

The default level (`info`) lets the event through. With a stricter `RUST_LOG`, keep it explicitly:
`RUST_LOG=warn,gitfacet::audit=info`.

The gateway only emits this event on its standard output. It does not store it, sign it or prevent its
alteration: retention and immutability come from the log sink the operator connects. Filter on the
target `gitfacet::audit` to route it to durable, access-restricted storage. It is personal data.

## Overhead

Method: `telemetry_overhead` in `server/crates/gateway/src/proxy.rs`
(`cargo test --release -p git-acl-gateway --lib -- --ignored --exact proxy::tests::telemetry_overhead --nocapture`).
Two gateways in the same process, in front of the same in-process fake josh: one with telemetry
disabled, one exporting every span (`OTEL_TRACES_SAMPLER_ARG=1`) over OTLP/HTTP to a receiver on
127.0.0.1 that decodes each export. Each round sends 5,000 sequential authenticated
`GET info/refs?service=git-upload-pack` requests (cache-warm: about 12 spans per request,
`gateway.queue` included) to each gateway, after a 500-request warm-up. Apple M5, 10 cores, macOS,
release build, 2026-12-11.

First measurement, on an otherwise idle machine, before the `gateway.queue` phase existed (11
spans per request):

| Round | Off: mean / p50 / p99 (µs) | On: mean / p50 / p99 (µs) |
|---|---|---|
| 0 | 141 / 131 / 256 | 147 / 132 / 303 |
| 1 | 138 / 120 / 363 | 149 / 132 / 362 |
| 2 | 100 / 91 / 190 | 115 / 102 / 249 |

With every span exported, a light request cost about **6 to 15 µs more** (5 to 15 %), on
requests that take about 0.1 ms end to end; in production a request includes josh and GitHub
round trips of tens of milliseconds, so the relative cost is far smaller.

Second measurement, with the current code, on the same machine while it was heavily loaded by
other work (load average about 23):

| Round | Off: mean / p50 / p99 (µs) | On: mean / p50 / p99 (µs) |
|---|---|---|
| 0 | 179 / 129 / 1408 | 174 / 166 / 432 |
| 1 | 126 / 111 / 271 | 277 / 242 / 1116 |
| 2 | 287 / 184 / 1992 | 208 / 168 / 882 |

Under that load the noise between rounds (±150 µs) is larger than the cost of telemetry, so this
run neither confirms nor changes the first figure; the added work per request is one span and a
few atomic operations. The receiver got 945 POSTs for 186,002 spans. With telemetry disabled,
one `timed()` call plus one `observe::record()` call outside a traced request cost **23 ns**
together (1,000,000 iterations; 26 ns in the first measurement).

Build cost: the release `git-acl-gateway` binary grows from 9.3 MB (9,289,424 bytes) without
telemetry to 11.0 MB (10,961,488 bytes), macOS arm64, from the OpenTelemetry crates and the
protobuf code of OTLP. Gzip support reuses the compression library the gateway already had.

## Hosted services with a free tier

Checked on the vendors' own pricing pages on 2026-12-11. Prices and quotas change; re-check them
before signing up. All four accept OTLP/HTTP.

| Service | Free allowance | Retention | Catch | Source |
|---|---|---|---|---|
| Grafana Cloud (Free) | Traces 50 GB/month, logs 50 GB/month, metrics 10,000 active series/month, 3 active users | 14 days | Hard limits on the free tier; EU regions available | [grafana.com/pricing](https://grafana.com/pricing/), OTLP setup: [grafana.com/docs/…/send-data-otlp](https://grafana.com/docs/grafana-cloud/send-data/otlp/send-data-otlp/) |
| Honeycomb (Free) | 20 million events/month, 100 million metric data points/month | Not stated on the pricing page | Each span counts as one event; 2 triggers; US or EU (`api.eu1.honeycomb.io`) instance | [honeycomb.io/pricing](https://www.honeycomb.io/pricing), OTLP setup: [docs.honeycomb.io/send-data/opentelemetry](https://docs.honeycomb.io/send-data/opentelemetry/) |
| Axiom (Personal) | 500 GB/month data loading, 10 GB-hours query compute, 25 GB storage | 30 days | "For individual developers and small projects" | [axiom.co/pricing](https://axiom.co/pricing) |
| Better Stack (free observability) | 3 GB traces, 3 GB logs, 30 GB metrics | 3 days for traces and logs | "Free for personal projects"; very short retention | [betterstack.com/pricing](https://betterstack.com/pricing) |

Rough volume: at ~12 spans per Git request and full sampling, 20 million Honeycomb events are
about 1.7 million requests per month; on Grafana Cloud the binding limit is 50 GB of traces
(the local measurement above sent about 150 bytes per span over the wire, so tens of millions of
requests). `OTEL_TRACES_SAMPLER_ARG` lowers trace volume without affecting metrics.

**Recommendation: Grafana Cloud Free.** It is the only one of the four whose free tier is meant
for ongoing use by a team (not "personal" use), it covers both signals with generous volume
(50 GB of traces, 10,000 metric series where this gateway can use at most 3,866), retention is two
weeks, EU regions exist, and the setup is exactly the three variables above (endpoint plus a
`Basic` authorization header). Honeycomb is the runner-up for trace analysis; its event quota is
the tighter limit.

No account was created and no data was sent to any of these services while preparing this
change.

## Railway deployment

The SaaS Railway module wires the optional Grafana Cloud settings to the gateway service.
`OTEL_EXPORTER_OTLP_ENDPOINT` is a variable and `OTEL_EXPORTER_OTLP_HEADERS` is a sensitive
variable. Both default to empty, which leaves export disabled and keeps `oss-demo` unchanged.
Staging uses `OTEL_TRACES_SAMPLER_ARG=1`, production uses `0.25`, and both set
`OTEL_EXPORTER_OTLP_COMPRESSION=gzip`. GitHub Actions passes the endpoint variable and header
secret through `TF_VAR_*` without printing either value.
