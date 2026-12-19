# Synthetic FacetEngine benchmark

This fixture is deterministic and Git-only. The Rust generator uses `ChaCha20Rng::seed_from_u64`
and records the seed in `manifest.json` and benchmark reports. It creates 500 identities and 500
facet specifications, nested groups, five exclusive teams, K=1/10/100/500 grant/revoke folders,
K=10/100/500 shared folders, 100
individual `files:` grants, three closed directory levels, pending and reassigned identities,
permission-only and org-only commits, hidden-only content, and exact `git mv` operations in both
directions.

## Commands

```bash
tests/facet-engine/run.sh --profile quick --seed 43914 --generate-only
tests/facet-engine/run.sh --profile quick --out /tmp/facet-quick --generate-only
tests/facet-engine/run.sh --profile month --out /tmp/facet-month --report-out /tmp/facet-month/report.json
tests/facet-engine/run.sh --mode gateway-http \
  --gateway-url http://127.0.0.1:8080/tenant/repo.git \
  --gateway-storage /tmp/gateway-state/default/tenant/repo \
  --out /tmp/facet-http --report-out /tmp/facet-http/report.json
```

For HTTP runs, point the gateway upstream at `<out>/repo.git` before the first request.
Pass the gateway repository directory containing `main.git` and `facets.git` to
`--gateway-storage` to measure the actual object stores, including split commit graphs.
The read matrix materializes six personas. The first permission push also materializes
the other active facets. Later grants measure checkpoint reuse on the populated cache.
The harness sends real Smart HTTP requests and records actual probe counts separately
from the configured 100,000-object budget.

## `engine-cli` adapter contract

With `--engine-bin PATH`, the adapter accepts these commands and returns zero on success. Output is
not parsed.

```text
PATH sync --repo <bare-repo> --profile <quick|month|year>
PATH project --repo <bare-repo> --facet <filter-hash> --head main
PATH push --repo <bare-repo> --branch <branch> --old <old-oid> --new <new-oid>
PATH upload-pack --repo <bare-repo> --namespace <filter-hash>
```

The benchmark writes a changed-path commit graph on the fixture, calls `project` for
each identity, then calls `sync` to verify and repack the namespaces. Use `gateway-http`
for live pushes and hidden-object probes.

## Go/No-Go gates

Reports include p50, p95 and p99 latency, throughput, RSS, CPU, repository bytes, alternates and
graph bytes, packfile count, queue depth, projected commits, per-K grant/revoke timings, and status.
Fixture-only runs are explicitly marked `FIXTURE_ONLY` and do not claim an authorization Go gate.
**GO** requires zero
authorization leaks in the configured 100,000-probe budget, 500 facets, the selected profile commit
count, K targets 1/10/100/500, and less than 60% of the 20 GiB baseline volume. Full release gates
also require incremental/from-scratch and Josh-oracle tree equality, push-tip equality, race safety,
bounded queue growth, and a measured launch SLO.
