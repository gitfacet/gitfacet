# Native materialized-facet load campaign

**Runbook version 1.0 — 2026-12-21**

This campaign is the release gate for the native `main.git` and `facets.git` engine. It combines
`tests/e2e/run-load.sh`, the P1 peak-writer scenario in `tests/e2e/load/cases.sh`, and the 500-facet
benchmark in `tests/facet-engine/bench.py`.

## Findings from the live E2E failures

The 11 recent `cd-e2e-live` runs contain six failures.

| Runs | Evidence | Classification |
| --- | --- | --- |
| `50771834289`, `50771963119`, `50779575411`, `50789620235`, `50801533503` | Endurance reported `45/45` clones and `45/45` pushes. The later GitHub suite reported the same L2a–L3 refusal wording failures and `5/13` scenarios. | Pre-PR #298 assertion drift. The gateway image emitted the old disconnect text while the tests required the new direct refusal wording. These runs do not show an endurance or pack failure. |
| `50886346159` | Endurance reported `45/45` clones, `44/45` pushes, and `44` upstream commits. No client stderr or endurance container log was retained by the workflow step. | Genuine harness/runtime instability. `run-endurance.sh` called `docker exec ... git repack -Adl` directly in the live facet repository after every round. That bypassed the native reader and writer coordination and could remove objects while a request still held a reader. AMD64-on-ARM64 emulation was also visible, so the exact failed round was lost. |

`tests/e2e/run-endurance.sh` now leaves the facet repository untouched by the harness, records the complete Git
output with its round number, snapshots relevant gateway lines, runs a non-mutating full
`git fsck --full --no-dangling` across both `main.git` and `facets.git`, and reports pack counts without enforcing the old Josh 28-pack ceiling. The live workflow
uploads `tests/e2e/.work/endurance/**` together with the GitHub suite logs on every outcome.

The native maintenance implementation is in `server/crates/facet-engine/src/maintenance.rs`.
The engine now schedules bounded native maintenance after object-writing projections and
`publish_push_and_fanout`. It coalesces requests per repository, uses geometric repacking under the
facet writer lock only after readers drain, and exports cumulative scheduler counters. The campaign
must never compensate by running `git repack` from a shell. The benchmark `sync` command remains the
explicit maintenance path used for engine CLI verification. Routine geometric maintenance does not
reclaim unreachable objects from revoked facets, which remains a separate purge policy concern.

## Dec 11 baseline and launch targets

The Dec 11 stress baseline accepted **1 of 50** peak pushes. Refusals took **4–46 seconds** and the
load was measured against the previous engine. The native campaign records the same dimensions with
these targets.

| Area | Launch target | Evidence |
| --- | --- | --- |
| Reads and clones | Distinct-facet reads complete with zero authorization leaks. Warm no-op p50 is at most 1 s. | `run-load.sh` B1, J1, N1 and the HTTP matrix in `bench.py`. |
| Peak writes | P1 runs 50 concurrent writers. Acceptance is measured separately for `main` and feature branches, with a documented rate above the Dec 11 `1/50` baseline and no loss of an accepted commit. `main` attempts are expected to serialize and stale-main refusals are counted separately. Accepted-push p50 is at most 5 s, p95 at most 15 s, and p99 is reported separately from refusal latency in `peak_push_latency_*_ms` and `peak_refusal_latency_*_ms`. | P1 `measures.tsv`, upstream commit count, and per-writer `.out` files. |
| Queue behavior | Fast admission refusals must be HTTP 503 with `Retry-After` in under 1 s and are measured as `peak_push_http_503`. A request that received HTTP 200 before the write queue expired reports the side-band `ng` message and is measured separately as `peak_push_queue_timeout_ng`. No accepted push may be missing upstream. | P1 `peak_push_http_503`, `peak_push_queue_timeout_ng`, gateway logs, and upstream token checks. |
| Permission fan-out & rebuild | K=1, 10, 100 and 500 grant/revoke pushes are measured against a live gateway, and a full 200,000-commit rebuild stays under the 300 s hard ceiling. | Live `--mode gateway-http` run (`grant_timings_by_k` / `revoke_timings_by_k`, not populated by `load.yml`'s `--mode engine-cli`), plus a timed cold `month` rebuild (the workflow's `engine-cli` `benchmark.json` records per-facet `project` + `sync` hooks in `engine_hook_timings_seconds`, `graph_write_seconds`, and fixture manifest coverage in `v1_fanout_targets`, not a combined cold-rebuild duration). |
| Pack stability | Zero lost accepted pushes, zero `slotmap`, corruption, or integrity errors. Pack count is reported for sizing. Native maintenance logs and deferred-reader counts are retained. | Endurance `container.log`, `fsck-*`, gateway snapshots, and benchmark pack metrics. |
| Capacity | Combined `main.git` + `facets.git` remains below 60% of the 20 GiB baseline volume. | `bench.py` Go/No-Go report. |

The OpenSpec V1 envelope (`openspec/specs/load-robustness/spec.md`) guarantees 2 GiB of packed data,
200,000 files at the head, 200 identities, 500 grants, 100 simultaneous clients and 6 pushes per
minute. Separately, the `month` engine benchmark fixture scales history depth to 200,000 commits
across 500 facets. The campaign deliberately records behavior outside the V1 envelope as a separate
capacity observation.

## Local execution

Run the static checks first.

```bash
bash -n tests/e2e/run-endurance.sh tests/e2e/run-load.sh tests/e2e/load/lib.sh tests/e2e/load/cases.sh
shellcheck tests/e2e/run-endurance.sh tests/e2e/run-load.sh tests/e2e/load/lib.sh tests/e2e/load/cases.sh
```

Build one native release image, then run a small harness smoke test when Docker is available.

```bash
./dist/assemble.sh /tmp/git-acl-dist-load

docker build -t git-acl-dist:load -f /tmp/git-acl-dist-load/Dockerfile /tmp/git-acl-dist-load

ENDURANCE_IMAGE=git-acl-dist:load ENDURANCE_ROUNDS=4 \
  bash tests/e2e/run-endurance.sh

LOAD_IMAGE=git-acl-dist:load LOAD_PROFILE=small \
  bash tests/e2e/run-load.sh A1 B1
```

For the full local campaign, use the large synthetic repository and P1.

```bash
LOAD_IMAGE=git-acl-dist:load LOAD_PROFILE=large LOAD_CAMPAIGN=1 \
  bash tests/e2e/run-load.sh
```

`LOAD_SCENARIOS` is now honored by `run-load.sh`, and P1 is appended only when it is absent.
Passing positional scenarios remains supported.
Set `LOAD_PEAK_WRITERS=4` for a short smoke run of P1. The release gate uses the default 50 and
production admission setting of eight concurrent pushes. Set `LOAD_P1_MAX_CONCURRENT_PUSHES=50`
for an acceptance soak that lets every feature-branch request enter the repository queue. Set
`LOAD_P1_HOLD_SECONDS=1` and `LOAD_P1_QUEUE_SECS=3` to force and measure fast HTTP 503
admission refusals and side-band `ng` write-queue timeouts separately.

## 500-facet engine benchmark

Generate the deterministic fixture and run the native engine adapter. The month profile contains
200,000 commits and 500 facets. The adapter's `sync` step validates namespaces and runs the native
commit-graph, multi-pack-index and repack maintenance path.

```bash
cd server
cargo build --locked -p gitfacet-engine --example facet-bench-driver
cd ..

tests/facet-engine/run.sh \
  --profile month \
  --mode engine-cli \
  --engine-bin "$PWD/server/target/debug/examples/facet-bench-driver" \
  --out "$PWD/.work/facet-month" \
  --report-out "$PWD/.work/facet-month/benchmark.json"
```

Review `benchmark.json`, `benchmark.md`, and the `gates` object. `ld_P1` enforces zero lost accepted
pushes (and at least one accepted push) while `bench.py` enforces its automated `gates` / `go_no_go`
checks. From the `load.yml` (`--mode engine-cli`) artifacts (`measures.tsv` and `benchmark.json`),
operators verify P1 accepted-push p50 <= 5 s / p95 <= 15 s, `engine_hook_timings_seconds` /
`graph_write_seconds`, `packfile_count` / `facets_packfile_count`, 500 facets, zero namespace leaks,
and the disk budget above. Because `--mode engine-cli` leaves `grant_timings_by_k` and
`revoke_timings_by_k` empty (its `v1_fanout_targets` gate only checks the fixture manifest) and
`bench.py` does not record a combined cold 200,000-commit rebuild metric, operators must separately
run `--mode gateway-http` with `--gateway-url` and `--gateway-storage` to collect K=1/10/100/500
grant/revoke push timings and live HTTP security probes, and time a full cold `month` rebuild
(< 300 s ceiling) before approving a production pilot. Use `--profile quick` for a CI smoke run.

## GitHub Actions execution

The manual `load.yml` workflow builds the same distributable image used by the local harness. Run
this command from a checkout with GitHub Actions permission.

```bash
gh workflow run load.yml --repo gitfacet/gitfacet --ref main \
  -f profile=large -f campaign=true -f scenarios=""
```

Use `-f scenarios="P1"` to run only the 50-writer campaign. The workflow uploads
`tests/e2e/.work/load/measures.tsv`, `results.md`, gateway logs, P1 per-writer `push-*.out` outputs,
and `benchmark.json` / `benchmark.md` (excluding the multi-GiB generated fixture repositories) as
the `load-large` artifact.
The `cd-e2e-live.yml` workflow uploads the endurance logs as part of `cd-e2e-live-logs`, including
round-specific `git-*.stderr`, gateway snapshots, `container.log`, and facet `fsck-*` files.

Before the first production pilot, attach the two workflow artifacts and the month benchmark report
to the release record. A missing runtime maintenance scheduler, any lost accepted push, a nonzero
integrity error, a `slotmap` line, or a failed Go/No-Go gate is a stop condition.
