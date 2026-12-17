# Materialized Facets (`FacetEngine`)

Design and implementation specification for replacing runtime `josh-proxy` filtering with a native Rust (`gix`) materialized-facet engine backed by two bare Git repositories (`main.git` + `facets.git` via `objects/info/alternates`) on persistent local NVMe storage.

## Documents in this folder

- **[`materialized-facets.html`](./materialized-facets.html)** — Visual architecture overview: storage layout (`main.git` + `facets.git`), `GIT_NAMESPACE` isolation + triple guard, V1 update-all-impacted-on-write policy (with V2 lazy fan-out valve), freshness gate, Git-native metadata, push invariants, and clean break from Josh.
- **[`spec.md`](./spec.md)** — Full implementation specification anchored in `gitfacet/gitfacet`'s crates (`proxy.rs`, `push.rs`, `acl`, `acl_store.rs`, `reference-repository`, `web/`):
  - Crate-by-crate integration map and what gets deleted (`josh-proxy`, `josh-pool`, `maintenance.rs`, `policy-josh`, `mirror/`).
  - Storage architecture, atomic Git ref transactions (`refs/namespaces/facets/<hash>/refs/heads/*`, `refs/facets-meta/<hash>/{upstream/*,periods,f2m,m2f}`), lean Railway starting footprint (20 GiB volume, 4–8 GiB RAM, scaled from benchmark measurements), S3/R2 DR snapshots, and multi-node Writer → Readers replication.
  - Resumable deterministic `project_facet` engine (trees, commits, GitHub merges, `GRANT`, `REVOKE`, `moves_at`, `commit-graph --changed-paths`).
  - Step-by-step specification of every Git, Web, and MCP operation — including the exact uncached latest-`H` / `cmd.old` previous-commit check and `--force-with-lease` CAS proof on push.
  - Gap & edge-case audit + 3-way property tests against the Josh oracle + deterministic 500-facet Git-only synthetic authorization & performance benchmark suite (`K = 1 / 10 / 100 / 500`) with Go/No-Go release gates.
- **[`benchmark-500-facets-month.md`](./benchmark-500-facets-month.md)** — Canonical 500-facet / 200,000-commit `month` benchmark report and **GO** decision (accompanied by raw JSON results [`benchmark-500-facets-month.json`](./benchmark-500-facets-month.json) and [`benchmark-500-facets-month-engine.json`](./benchmark-500-facets-month-engine.json)).
