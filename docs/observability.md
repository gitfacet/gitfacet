# Server observability

The gateway's baseline is structured stdout logging. Optional export is disabled by default and
uses the `GITACL_OTLP_ENDPOINT` and `GITACL_TELEMETRY_SAMPLE_PERCENT` variables documented in
[`server/README.md`](../server/README.md). The event allowlist is intentionally small and contains
operation, outcome, status, and duration only.

## Hosted services checked 2026-12-11

| Service | Free allowance and retention | OTLP | EU regions | Catch |
|---|---|---|---|---|
| Grafana Cloud | Free stack includes 50 GB logs, 10k metrics series, and 50 GB traces monthly, with limits and retention varying by product | Yes | Frankfurt available | Free stack requires account and can throttle at limits ([pricing](https://grafana.com/pricing/), checked 2026-12-11) |
| Honeycomb | Free plan includes 20M events/month and limited retention | Yes | EU endpoint available | Event-oriented pricing and retention limits ([pricing](https://www.honeycomb.io/pricing), checked 2026-12-11) |
| Axiom | Free plan includes daily ingest and retention quotas | Yes | EU datasets available | Quotas and features depend on plan ([pricing](https://axiom.co/pricing), checked 2026-12-11) |
| New Relic | Free tier includes 100 GB/month ingest and one full platform user | Yes | EU data center available | Overage is ingest-based and requires billing setup ([pricing](https://newrelic.com/pricing), checked 2026-12-11) |
| Better Stack | Free plan includes bounded log volume and short retention | Yes | EU hosting available | Trace support and retention are plan-dependent ([pricing](https://betterstack.com/pricing), checked 2026-12-11) |
| Railway | Project logs and metrics are included with the platform account | No general OTLP receiver | EU deployment regions vary | Useful zero-cost baseline, limited query and retention controls ([pricing](https://railway.com/pricing), checked 2026-12-11) |

Grafana Cloud is the recommendation for this workload because its free allowances cover a small
gateway, OTLP is native, and Frankfurt supports EU residency. The owner must create a Grafana Cloud
account and stack, select the Frankfurt region, create an OTLP HTTP token, and provide the OTLP
endpoint plus token through the deployment secret mechanism. No account was created and no data was
sent while preparing this change. Prices and quotas are volatile and must be rechecked at rollout.

Instrumentation adds one monotonic clock read and a small structured log event per request. The
export path is detached and capped at 250 ms. A local benchmark could not be run in this checkout
because the Rust toolchain (`cargo`) is unavailable.

Railway staging and production still need the two variables wired in `infra/` in a follow-up change.
