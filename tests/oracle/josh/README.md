# Josh oracle

This directory contains the test-only Josh compatibility oracle used by the FacetEngine property tests. `oracle.py` starts a temporary loopback `git http-backend` server for a local bare repository, runs one pinned `joshproject/josh-proxy:r26.08.28` container, fetches each requested view, and serializes the resulting Git graph. Batch mode keeps one server and one Josh process for many `(ref, filter)` queries.

The oracle prints one JSON document to stdout. Diagnostics are written to stderr. A single query uses `--repo /abs/repo.git --ref <branch-or-oid> --filter <josh-filter>`. Batch mode uses `--repo /abs/repo.git --batch queries.json`, where the input is an array of objects with `id`, `ref`, and `filter` strings.

The output is always an object with a `results` array. Each result has `id`, `head_commit` (a 40-hex object ID or `null`), and `commits`. Commits are oldest-first in topological order and contain `commit_oid`, `tree_oid`, `parents`, `author`, `committer`, `message`, and a `files` object. Each file entry contains `mode` and `blob_oid`. An empty view has `head_commit: null` and `commits: []`.

`self-test.sh` creates a disposable repository covering visible and closed folders, a `files:`-style path override, grant and revoke periods, and a retained rename across a masked period. It invokes the real pinned Docker image and checks cleanup. Run it from the repository root with `tests/oracle/josh/self-test.sh`.

These files are test fixtures only. Production Rust crates, binaries, and Docker images never import, copy, or depend on this directory or on Josh at runtime.
