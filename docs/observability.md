# Server observability

The gateway can export **performance telemetry** (spans and metrics) with OpenTelemetry, over
OTLP/HTTP (protobuf), to any receiver that speaks that protocol: a local OpenTelemetry Collector
or a hosted service. Export is **off by default**. The telemetry describes how a request went
(durations, sizes, counts, outcomes, which workspace and repository), never what it carried: no
file content, file name or path, branch or ref name, commit message, permission filter, request
path or query string, credential, e-mail address or user name.

Standard output logging is unchanged and separate (see [Existing log lines](#existing-log-lines)).

## Enabling export

Three standard OpenTelemetry variables, read once at startup by the gateway binaries
(`git-acl-gateway` and the SaaS binary):

| Variable | Meaning |
|---|---|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Base URL of the OTLP/HTTP receiver; `/v1/traces` and `/v1/metrics` are appended. Unset or empty: telemetry disabled. Must be `https://`, or `http://` to a loopback address (`localhost`, `127.0.0.1`, `::1`); anything else disables export with a warning at startup. |
| `OTEL_EXPORTER_OTLP_HEADERS` | `key=value,key2=value2`, sent with every export; values are URL-decoded (write a space as `%20`). This is where a hosted service's API key goes: **it is a secret**. Never logged by the gateway. |
| `OTEL_TRACES_SAMPLER_ARG` | Fraction of requests whose spans are exported, `0` to `1`, default `1`. Decided from the random trace id (OpenTelemetry's trace-id ratio sampler), never from the request's duration or content. Metrics always count every request. |

Example (Grafana Cloud; the endpoint and token come from the stack's "OpenTelemetry" page):

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=https://otlp-gateway-prod-eu-west-2.grafana.net/otlp
OTEL_EXPORTER_OTLP_HEADERS=Authorization=Basic%20<base64 of instance-id:token>
OTEL_TRACES_SAMPLER_ARG=0.25
```

Other `OTEL_*` variables are not part of the supported interface. The exporter library also
honours `OTEL_EXPORTER_OTLP_TRACES_HEADERS` / `OTEL_EXPORTER_OTLP_METRICS_HEADERS` and
`OTEL_EXPORTER_OTLP_COMPRESSION` (compression is not compiled in: setting it disables export).
Signal-specific endpoints, `OTEL_SERVICE_NAME` and `OTEL_RESOURCE_ATTRIBUTES` are ignored: the
resource is fixed (below).

### When the endpoint is unset

Nothing is built: no exporter, no HTTP client, no background thread or task, no connection. The
request path then does one `Option` check per request (no span, no body wrapper) and, per
instrumented phase, one task-local lookup that finds nothing (plus one clock read for the three
probes inside the core and identity crates). Measured: **26 ns per phase** for the two kinds of
no-op call together (see [Overhead](#overhead)).

### Delivery

- Spans go through OpenTelemetry's batch span processor: a bounded queue of 2,048 spans, exported
  every 5 s in batches of up to 512 by a dedicated thread. When the queue is full, new spans are
  **dropped**; a request never waits on export.
- Metrics are aggregated in memory and exported every 60 s by the periodic metric reader
  (cumulative temporality, the SDK default).
- Each export is one HTTP POST with a 10 s timeout, sent with the gateway's existing `reqwest` and
  `rustls` client stack (no second TLS library), no redirects followed, receiver responses read up
  to 64 KiB.
- On SIGTERM/SIGINT, after in-flight requests have drained, pending spans and metrics are flushed;
  the gateway waits at most 5 s for that flush.
- No incoming trace context (`traceparent` header) is read: every request starts a new trace.

## What is exported

### Resource (attached to everything)

| Attribute | Value |
|---|---|
| `service.name` | `gitfacet-gateway` |
| `service.version` | crate version |

### Spans

One root span per request, `gateway.request` (kind server), and one child span per phase that
ran. Probes (`/ready`, `/healthz`) produce no span.

Root span attributes:

| Attribute | Values |
|---|---|
| `operation` | `advertise`, `upload`, `receive_advertise`, `receive_pack`, `discovery`, `not_found` (see below) |
| `outcome` | `ok` (1xx–3xx), `refused` (4xx), `error` (5xx), `aborted` (handler cancelled before any response: client gone; no status attributes then) |
| `http.status_class` | `1xx` … `5xx` |
| `http.response.status_code` | integer |
| `bytes_in` | request body bytes read (integer) |
| `bytes_out` | response body bytes sent (integer) |
| `stream.end` | `completed`, `dropped` (body or handler dropped before the end: client gone), `error` (upstream stream failed) |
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
| `probe` | `/ready`, `/healthz` (metrics counter only) |
| `discovery` | `/.well-known/oauth-protected-resource` |
| `not_found` | anything else |

Child spans; each has `phase` (same as its name) and `outcome` (`ok`, `refused`, `error`, or
`aborted` for an interrupted response stream):

| Span | Measures | Extra attribute |
|---|---|---|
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
| `push.receive` | the whole `POST git-receive-pack` handling | |
| `push.run` | push validation and upstream write | |
| `push.replay` | replay of the pushed commits onto the full tree | |
| `response.stream` | sending the response body, from the handler's return to the last byte (or drop) | |

`identity.verify`, `acl.rules` and `acl.view` are reported by the core and identity crates through
`gitacl_core::observe` (below) and always carry `outcome=ok`: their result shows on the enclosing
span (`gateway.authenticate`, `acl.filter`, `directory.person`). `identity.verify` exists only with
the OIDC identity module.

Phases nest in time (for example `acl.rules` inside `acl.view` inside `acl.filter`); all child
spans are attached to the request span.

### Metrics

| Metric | Type | Unit | Attributes |
|---|---|---|---|
| `gitfacet.gateway.requests` | counter | requests | `operation`, `outcome`, `http.status_class` (absent when `outcome` is `aborted`) |
| `gitfacet.gateway.request.duration` | histogram | s | `operation`, `outcome`, `http.status_class` (not recorded for probes) |
| `gitfacet.gateway.phase.duration` | histogram | s | `phase`, `outcome`, plus `cache` or `key_cache` for the three phases above |
| `gitfacet.gateway.bytes` | counter | By | `operation`, `direction` (`in`, `out`) |
| `gitfacet.gateway.body.size` | histogram | By | `operation`, `direction` |
| `gitfacet.gateway.requests.active` | up-down counter | requests | `operation` (includes response streaming) |
| `process.memory.usage` | gauge | By | none; resident memory, Linux only (read from `/proc/self/status` at each export) |

Request duration ends with the **last byte of the response**, not when headers are ready: the
response body is wrapped in a counting body that ends the request when the stream finishes, fails
or is dropped. Byte counts are sums of chunk lengths; bodies are never decoded or inspected for
telemetry.

Every metric attribute has a fixed, short list of values, so the number of series is bounded
(roughly 7 operations × 3 outcomes × 5 classes for requests, 16 phases × 4 outcomes for phases).

### Example

One `git ls-remote` against a local gateway (two requests: git first asks without credentials and
gets 401, then retries). Output of `telemetry_example_ls_remote` (below), as decoded by a local
OTLP receiver from the protobuf it received:

```text
receiver: 2 POSTs, 8377 bytes, 2 with an authorization header
resource: service.name=gitfacet-gateway service.version=0.1.0
span gateway.request         0.308 ms operation=advertise outcome=refused http.status_class=4xx http.response.status_code=401 bytes_in=0 bytes_out=24 stream.end=completed
span response.stream         0.035 ms phase=response.stream outcome=ok
span gateway.authenticate    0.002 ms phase=gateway.authenticate outcome=ok
span tenant.resolve          0.001 ms phase=tenant.resolve outcome=ok
span josh.lease              0.003 ms phase=josh.lease outcome=ok
span upstream.head           0.002 ms phase=upstream.head outcome=ok
span acl.rules               1.116 ms phase=acl.rules outcome=ok cache=miss
span directory.person        1.224 ms phase=directory.person outcome=ok
span upstream.head           0.001 ms phase=upstream.head outcome=ok
span acl.rules               0.002 ms phase=acl.rules outcome=ok cache=hit
span acl.view                0.127 ms phase=acl.view outcome=ok cache=miss
span acl.filter              0.145 ms phase=acl.filter outcome=ok
span josh.advertisement      0.464 ms phase=josh.advertisement outcome=ok
span response.stream         0.013 ms phase=response.stream outcome=ok
span gateway.request         2.130 ms operation=advertise gitfacet.tenant.id=default gitfacet.repo=private/depot outcome=ok http.status_class=2xx http.response.status_code=200 bytes_in=0 bytes_out=247 stream.end=completed
metric gitfacet.gateway.requests operation=advertise outcome=ok http.status_class=2xx value=1
metric gitfacet.gateway.requests operation=advertise outcome=refused http.status_class=4xx value=1
metric gitfacet.gateway.phase.duration phase=acl.rules outcome=ok cache=miss count=1 sum=0.0011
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

## Privacy boundary: why it is hard to break

1. **One module.** All telemetry is produced by `server/crates/gateway/src/telemetry.rs`. Its
   public functions accept only closed enums (`Operation`, `Phase`, `PhaseOutcome`), numbers,
   HTTP status codes and `RepoIds`, which can only be built from a resolved `TenantContext` and
   keeps its workspace id and `owner/name`. No function takes a `&str`, a `String` or a
   `Display` value, so recording a path, a header or a ref name requires changing that module,
   which is the reviewed allowlist documented here.
2. **Core and identity crates do not depend on OpenTelemetry.** They report timings through
   `gitacl_core::observe`, whose only payload is a closed enum (`Probe`) and two instants. The
   gateway installs an observer per request (a task-local); outside it, probes are no-ops.
3. **Logs are never exported.** The generic `tracing` log stream is not bridged to OTLP, and
   must not be: existing log lines contain user data (below). The telemetry module itself only
   logs whether export is enabled and the sampling ratio.
4. **Fixed resource.** The resource is built without environment detectors, so
   `OTEL_RESOURCE_ATTRIBUTES` cannot add host names or other fields.
5. **No incoming trace context** is read, so a client cannot inject attributes or baggage.
6. **A canary test that can fail.** `telemetry_canary_never_leaves_the_process`
   (`server/crates/gateway/src/proxy.rs`) serves the gateway over real HTTP with in-memory
   OpenTelemetry exporters (spans and metrics) and a `tracing` layer capturing every field logged
   by the telemetry module. It sends requests whose path, query string, Basic credentials (user
   and token), pushed ref name, commit message, permission file names (hence the view filter) and
   response content carry a marker, then asserts that the marker appears in no exported byte, and
   that the expected spans and metrics are present (so the test cannot pass vacuously). It was
   checked by adding a line recording the request path through the telemetry module: the test
   failed ("spans contain the canary marker"), and passed again once the line was removed.

## Existing log lines

Standard output logs predate this telemetry and are **not** covered by the boundary above. Several
carry user data; nothing exports standard output today, but a generic log-to-OTLP bridge or a log
shipper would send them. Fixing them is a separate change:

| Location | Content |
|---|---|
| `proxy.rs`, `advertise` and `upload`, `tracing::debug!(…, %filter, "fetch: filter")` | the josh filter, which contains file and folder paths (debug level) |
| `proxy.rs`, `handle`, "unknown repository or access denied" | the requested repository path, even when unknown or forbidden |
| `proxy.rs`, `person` (three `warn!` lines) | `user` (directory name) and `sub` (identity-provider subject) |
| `proxy.rs` and `push.rs`, most `info!`/`warn!`/`error!` lines | `%user` (directory name), `%head` (commit SHA) |
| `proxy.rs`, "josh rejected advertisement" / "josh rejected upload-pack request" | up to 300 characters of josh's response body |
| `push.rs`, `run_push`, "write rejected by josh" | `upstream_summary(&stderr)`: an excerpt of josh/GitHub's error output |
| `push.rs`, "push failed", "pack rejected", "unreadable push" | interpolated error messages (`{e:#}`), which can name paths |
| `core/src/acl_store.rs`, "rules loaded" | commit and tree SHAs |

Follow-up: remove `%filter` and the repository path from these lines, replace `user`/`sub` by a
keyed hash, and log only error kinds instead of upstream excerpts.

## Overhead

Method: `telemetry_overhead` in `server/crates/gateway/src/proxy.rs`
(`cargo test --release -p git-acl-gateway --lib -- --ignored --exact proxy::tests::telemetry_overhead --nocapture`).
Two gateways in the same process, in front of the same in-process fake josh: one with telemetry
disabled, one exporting every span (`OTEL_TRACES_SAMPLER_ARG=1`) over OTLP/HTTP to a receiver on
127.0.0.1 that decodes each export. Each round sends 5,000 sequential authenticated
`GET info/refs?service=git-upload-pack` requests (cache-warm: about 11 spans per request) to each
gateway, after a 500-request warm-up. Apple M5, 10 cores, macOS, release build, 2026-12-11.

| Round | Off: mean / p50 / p99 (µs) | On: mean / p50 / p99 (µs) |
|---|---|---|
| 0 | 141 / 131 / 256 | 147 / 132 / 303 |
| 1 | 138 / 120 / 363 | 149 / 132 / 362 |
| 2 | 100 / 91 / 190 | 115 / 102 / 249 |

With every span exported, a light request costs about **6 to 15 µs more** (5 to 15 %), on
requests that take about 0.1 ms end to end; in production a request includes josh and GitHub
round trips of tens of milliseconds, so the relative cost is far smaller. The receiver got 872
POSTs for 170,502 spans. With telemetry disabled, one `timed()` call plus one
`observe::record()` call outside a traced request cost **26 ns** together (1,000,000 iterations).

Build cost: the release `git-acl-gateway` binary grows from 9.3 MB to 11.2 MB (macOS arm64,
same machine), from the OpenTelemetry crates and the protobuf code of OTLP.

## Hosted services with a free tier

Checked on the vendors' own pricing pages on 2026-12-11. Prices and quotas change; re-check them
before signing up. All four accept OTLP/HTTP.

| Service | Free allowance | Retention | Catch | Source |
|---|---|---|---|---|
| Grafana Cloud (Free) | Traces 50 GB/month, logs 50 GB/month, metrics 10,000 active series/month, 3 active users | 14 days | Hard limits on the free tier; EU regions available | [grafana.com/pricing](https://grafana.com/pricing/), OTLP setup: [grafana.com/docs/…/send-data-otlp](https://grafana.com/docs/grafana-cloud/send-data/otlp/send-data-otlp/) |
| Honeycomb (Free) | 20 million events/month, 100 million metric data points/month | Not stated on the pricing page | Each span counts as one event; 2 triggers; US or EU (`api.eu1.honeycomb.io`) instance | [honeycomb.io/pricing](https://www.honeycomb.io/pricing), OTLP setup: [docs.honeycomb.io/send-data/opentelemetry](https://docs.honeycomb.io/send-data/opentelemetry/) |
| Axiom (Personal) | 500 GB/month data loading, 10 GB-hours query compute, 25 GB storage | 30 days | "For individual developers and small projects" | [axiom.co/pricing](https://axiom.co/pricing) |
| Better Stack (free observability) | 3 GB traces, 3 GB logs, 30 GB metrics | 3 days for traces and logs | "Free for personal projects"; very short retention | [betterstack.com/pricing](https://betterstack.com/pricing) |

Rough volume: at ~11 spans per Git request and full sampling, 20 million Honeycomb events are
about 1.8 million requests per month; on Grafana Cloud the binding limit is 50 GB of traces
(the local measurement above sent about 150 bytes per span over the wire, so tens of millions of
requests). `OTEL_TRACES_SAMPLER_ARG` lowers trace volume without affecting metrics.

**Recommendation: Grafana Cloud Free.** It is the only one of the four whose free tier is meant
for ongoing use by a team (not "personal" use), it covers both signals with generous volume
(50 GB of traces, 10,000 metric series where this gateway uses a few hundred), retention is two
weeks, EU regions exist, and the setup is exactly the three variables above (endpoint plus a
`Basic` authorization header). Honeycomb is the runner-up for trace analysis; its event quota is
the tighter limit.

No account was created and no data was sent to any of these services while preparing this
change.

## Follow-up in `infra/`

Not done in this change (`infra/` is managed separately). To turn export on in staging and
production, the gateway service needs three variables, created by the infrastructure code:

- `OTEL_EXPORTER_OTLP_ENDPOINT`: the stack's OTLP endpoint (not secret);
- `OTEL_EXPORTER_OTLP_HEADERS`: `Authorization=Basic%20<base64 of instance-id:token>`
  (**secret**: store it as a secret variable, never in plain configuration or in the
  repository);
- `OTEL_TRACES_SAMPLER_ARG`: for example `1` in staging, `0.25` in production.

The account, the stack and the token have to be created by the owner first.
