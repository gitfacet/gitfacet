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
`publish_push_and_fanout`. It coalesces requests per repository, packs loose objects in slices and
merges packs in batches while reads and projections go on, and holds the facet writer lock only to
delete packed loose objects, after readers drain. It exports cumulative scheduler counters. The
campaign must never compensate by running `git repack` from a shell. The benchmark `sync` command
remains the explicit maintenance path used for engine CLI verification. Routine maintenance does not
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

P1 creates its feature branches directly upstream, so the feature series measures pushes to existing
branches. Branch creation through the gateway is measured apart, after the burst:

- `peak_feature_create_race_*`: five creations while a colleague moves the visible tip of `main`
  ([issue #328](https://github.com/gitfacet/gitfacet/issues/328)).
- `peak_feature_create_refused_by_hidden_branch`: 1 when an open branch whose changes the caller
  cannot read blocks that caller's creation, 0 when it does not
  ([issue #333](https://github.com/gitfacet/gitfacet/issues/333)).

## 500-facet engine benchmark

Generate the deterministic fixture and run the native engine adapter. The month profile contains
200,000 commits and 500 facets. The adapter's `sync` step runs the native packing, multi-pack-index and
commit-graph maintenance path, then validates namespaces.

```bash
cd server
cargo build --release --locked -p gitfacet-engine --example facet-bench-driver
cd ..

tests/facet-engine/run.sh \
  --profile month \
  --mode engine-cli \
  --engine-bin "$PWD/server/target/release/examples/facet-bench-driver" \
  --out "$PWD/.work/facet-month" \
  --report-out "$PWD/.work/facet-month/benchmark.json"
```

Review `benchmark.json`, `benchmark.md`, the `cold_rebuild` object, the incremental table, and the
`gates` object. `ld_P1` enforces zero lost accepted pushes while `bench.py` enforces its automated
`gates` / `go_no_go` checks. The release driver records the optimized build profile, one-facet and
all-facet cold wall times, graph-write time, object-store sizes, and independent sequential and
fan-out incremental cohorts. Use `--profile quick` for a CI smoke run.

## GitHub Actions execution

The manual `load.yml` workflow runs three serialized jobs. The `part` input selects `all`, `p1`,
`engine`, or `gateway`, and skipped parts are recorded in each artifact as requested rather than
being treated as passing evidence. The P1 and scenario job runs
`run-load.sh` with the selected profile and uploads scenario measures, gateway logs, fsck logs,
maintenance evidence, and P1 writer output. With `campaign=true`, it runs a second P1 soak labelled
`concurrency-50` at `LOAD_P1_MAX_CONCURRENT_PUSHES=50` and uploads its fsck and maintenance files.
The engine-cli job uses an optimized release driver and records cold rebuild and incremental
projection evidence. The gateway-http job installs the Rust toolchain needed by the fixture
 generator, starts a writable HTTP upstream and the distributable gateway, then records live
Smart-HTTP samples. Each job has its own timeout, resource report, free disk check, and artifact with
`if: always()`. The jobs use `needs` and `always()` so a failed earlier job does not suppress later
campaign evidence.

Every job runs on the self-hosted runner named by `GITFACET_CI_HEAVY_RUNNER` or
`GITFACET_CI_RUNNER`. There is no fallback to a billed GitHub-hosted runner. Start the workflow only
when no `ci` run is active: both use the same machine, and a shared machine also distorts the
measures. A job stops before any work when the runner has less than 20 GiB free for the large
profile, or 8 GiB for the small one. A large campaign keeps the machine busy for several hours, so
start one `part` at a time when pull requests are waiting.

```bash
gh workflow run load.yml --repo gitfacet/gitfacet --ref main \
  -f profile=small -f campaign=true -f part=all -f scenarios=""
```

That command is a small-profile rehearsal and is not release evidence. The release campaign
uses the large profile, also from `main`.

```bash
gh workflow run load.yml --repo gitfacet/gitfacet --ref main \
  -f profile=large -f campaign=true -f part=all -f scenarios=""
```

The gateway report keeps raw `grant_timings_by_k` and `revoke_timings_by_k` records. Each
`ordinal` counts previous permission push attempts, starting at zero after the root content
smoke push. The initial K=1 grant materializes the remaining facets. Its paired revoke restores
the starting permissions. Both have `setup_pair=true` and stay out of warm statistics. The
first grant alone has `cold=true`.

Each warm round visits every K once and always pairs a GRANT with its REVOKE. The default
orders are (1, 10, 100, 500), (100, 500, 1, 10), (10, 1, 500, 100) and (500, 100, 10, 1).
`GATEWAY_SAMPLES` requests a minimum round count, rounded up to an even number of at least
four. The second half mirrors the first so that every K has the same mean and median ordinal
within each action. Warm p50 uses the midpoint of the two central values for even sample counts.
Check sample counts and failures first. Missing or invalid observations can break the balance.

Read client wall time and server `total_ms` separately. Compare the p50 and maximum of
`author_ms`, `policy_ms` and `fanout_ms` in `grant_stats_by_k` and `revoke_stats_by_k`.
K counts affected people. Check actual publication work in `targets`, `updated`, `failed`
and `published`. A publication line is matched at the individual push log offset. Missing lines
remain missing evidence. `policy_drift` fits policy milliseconds against ordinal by ordinary
least squares across accepted pushes with timings, including the initial pair. The slope
estimates additional policy cost per earlier push, the intercept estimates cost at ordinal zero,
and R² describes how well a linear trend fits. Inspect the raw series for nonlinear growth
before attributing a timing difference to K.
The growth has a known cause: every permission push recomputes each person's view over the whole
rights history ([issue #332](https://github.com/gitfacet/gitfacet/issues/332)).

`peak_author` identifies the highest recorded author time. For this single-repository run the
gateway log timestamp minus `total_ms` estimates when publication began. The first `author_ms`
of that interval is compared with each completed maintenance pass ending at its log timestamp
and lasting `duration_ms`. Each match gives the pass's longest `exclusive_ms` and the estimated
`pass_overlap_ms` with the author phase. The log does not time the writer's actual lock wait
or locate the exclusive section precisely. An empty list with `timestamp_available=false`
means the correlation lacks timing evidence.

`maintenance.jsonl` parses the structured `facet maintenance completed|deferred|failed|skipped`
contract and still accepts the fallback and deferred warnings of images built before that contract.
Missing maintenance lines are recorded as zero. Store checks record
pack count, loose object count, byte size, and full fsck status for `main.git` and `facets.git` at
load completion and after a bounded 180-second settle deadline. The settle result records whether
both stores reached `below-threshold` or the bounded wait ended with `deadline`. The helper never invokes repack,
gc, prune, or another mutating Git command. fsck also fails when a maintenance
pass deletes objects while it reads them, so an attempt that fails while the store changes is
repeated, for 15 minutes at most. An error on a store that did not change, a slotmap/corruption log
line, or volume use above 12 GiB is a failure reason.

The cold report labels three interpretations. `one_facet_wall_seconds` is one facet over the full
history. `facet_count`, `workers`, `graph_write_seconds`, `policy_history_seconds`,
`projection_wall_seconds`, and `total_wall_seconds` separate the all-facet work and identify the
wall time compared with the 300-second ceiling. `gateway_first_successful_read_seconds` is the
first successful read after an empty gateway cache. Incremental rows are independent per
`(head advance, K)`, advance one main branch, assert checkpoint reuse, and report separate
in-scope and out-of-scope series with sequential and fan-out wall times, policy-history time,
process-startup probe time, objects, bytes, and counts of the commits in each scope.
`visible_scope_facets` and `outside_scope_facets` are expected values derived from the fixture
permissions, not observed results. These rows measure cost. The engine tests and the gateway-http
security probes check what each facet contains.

The large-profile job limits are 240 minutes for P1/scenarios and 300 minutes for the engine
benchmark and for gateway-http. The expected peak workspace is 10--14 GiB for P1/scenarios and
14--18 GiB for each of the two others. The small P1 uses a 3 GiB tmpfs, so its cache-volume check does not
prove the persistent 12 GiB capacity gate. Only the large P1 profile uses a volume for that gate.
The large P1 gateway limit is 6 GiB with 512 pids and a Docker volume. The gateway-http runner uses
4 GiB with 512 pids and a 3 GiB tmpfs.

The month duration estimate is derived from the small artifact rather than a fixed promise. P1 has
50 writers in each of the concurrency-8 and concurrency-50 bursts plus the five-writer branch
creation race. Its estimate uses the measured p95 for each series and scales by the requested
writer count. Engine CLI has 500 cold projections, 48 incremental cells, 7,332 timed facet
projections, 48 policy-history preparations, and 48 batched untimed catch-up processes. Its
history-dependent times scale by the month-to-quick commit ratio, while per-facet times scale by K.
Gateway HTTP has six persona clone rounds, 34 permission pushes by default (one setup pair and
four warm rounds of four pairs), and the configured security probe budget across six categories.
The report's measured per-operation medians and p95 values are multiplied by those counts and
compared with the 240-minute P1 and 300-minute engine and gateway limits. If any estimate exceeds
70 percent of its job bound, split that job before starting the large campaign.
The gateway-http runner uses 4 GiB by default with the same pids and tmpfs limits. These are
planning bounds. The 12 GiB cache limit remains a release gate, so exceeding it is a NO-GO.
