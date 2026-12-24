# GitFacet formal verification

[ADR-027](../docs/adr/ADR-027-formal-verification-architecture.md) and the
[OpenSpec change](../openspec/changes/add-formal-verification/) define the assurance boundary.

## Trusted Computing Base (TCB) & Scope Limitations

The following results depend on the input assumptions and the correctness of the systems that implement them.

| Evidence | Scope |
| --- | --- |
| Lean 4.36.0 | 92 audited theorems about the mathematical model of identity, ACL resolution, filter compilation, history, projection, DAG rewriting, filtered pulls, sequential push policy, CI authority and merge protection. Each theorem has its own premises. |
| Stateright | Exhaustive exploration within the declared finite state spaces of M1–M7. Hardened and negative-control protocols are models. |
| Kani | Bounded symbolic Rust proofs for individual harnesses in `acl`, `gitacl-core` and `gitfacet-engine`, subject to each harness's assumptions and unwind bounds. |
| Conformance | 40 generated scenarios, 84 CI cases, 45 merge cases, 24 path patterns and live randomized comparisons with the compiled Lean `eval-oracle` link the model to code. Agreement on tested inputs does not establish equivalence for all inputs. |

**Shared metadata assumption.** In `GitFacet/DagEngine.lean`, commit messages, author names
and emails, timestamps, and commit DAG topology are assumed shared. A projection may preserve
information in those fields. Hiding a path does not redact its name from a commit message.

**Unproven TCB.** Production relies on the YAML parser (`yaml-serde`), Git object and pack
plumbing (`gix` and `git` subprocesses), PostgreSQL, Better Auth, runtime caches, the Axum HTTP
router and TLS, HMAC middleware, the Next.js `web/` BFF and the GitHub upstream API. The Lean
kernel checker, compiler, JSON adapters, test generators and toolchains also have distinct trust
roles. Deployment configuration, side channels and resource exhaustion need separate review.
**End-to-end confidentiality is therefore not mathematically proven.**

**CI and merge protection boundary.** The CI theorems start after authentication and stop at the
grant of a claim. Trusted and outside every proof here: OIDC verification, the derivation of
runner names and SHA-256, the secret store and GitHub sealed secrets, PostgreSQL's compare-and-swap,
the Fly machine or GitHub runner, and the executor that runs the commands and captures their output.
A multi-provider runner protocol (Runner Protocol v1, or any later P2 executor) is not in
production; its `(workspace, pool)` identity is an input of the model, and its transport,
attestation and sandbox would join the trusted base. An authorized job can print the secrets it
receives: the guarantee is about who can cause that and who can read the log.

## Running the checks

Install the pinned Lean toolchain using Elan, Rust with Clippy and rustfmt, and Node.js 24.
Run from the repository root.

```sh
npm ci --ignore-scripts --prefix web
bash formal/scripts/verify.sh
```

The runner builds both Lean executables, checks for forbidden tokens in all project Lean
sources and compares the audited theorem list with the kernel declarations. Only
`propext`, `Classical.choice` and `Quot.sound` are permitted dependencies. Lake resolves no
external packages. The runner compares fresh vectors in a temporary directory, runs the
standalone Rust workspace and selected server and Web checks. To refresh reviewed scenarios,
run `(cd formal/lean && lake exe export-vectors ../vectors)` and inspect the JSON diff.

The dedicated GitHub Actions entry point for Kani is `.github/workflows/formal-kani.yml`.
Run `bash formal/scripts/verify-kani.sh` locally with Kani installed. The combined runner
uses Kani when available, with `RUN_KANI=1` to require it or `SKIP_KANI=1` to omit it.
A successful combined run without Kani provides no Kani result.

The frozen inventory in `verify-kani.sh` holds 22 harnesses: 15 in `acl`, 2 in `gitacl-core` and 5
in `gitfacet-engine`. Two of them cover the CI workflow code (`workflow_kani.rs`):

- `kani_workflow_short_path_accepts_only_the_root`: among all ASCII paths of 17 bytes, the
  length of `.gitfacet/ci.yaml`, only that path is a workflow, and its folder is the root;
- `kani_log_view_fails_closed_without_rights`: with an empty policy and an empty recorded scope,
  neither a known nor an unknown caller can read a run.

Splitting a symbolic path, Unicode folding and YAML parsing did not finish within 300 seconds per
harness. Folder confinement, the `.org` exclusion, case variants, job ID bounds and the symmetry of
changed secret folders are therefore **not** proven by Kani. `ci_conformance.rs` checks them by
enumerating finite sets of inputs on the production functions.

## Model and implementation checks

The standalone Cargo workspace imports production crates by path. M1–M4 cover freshness,
tenant separation, advertisement expiry and push races. M5a explores six events, two fetch
slots and three tenant/repository keys. Purging one key must leave both its same-tenant
neighbor and a different tenant's namesake repository unchanged. In-flight publication
requires the matching generation. M5b checks nonce replay under bounded capacity. M6
compares pinned and unpinned tree/blob reads. A passing pinned model is no guarantee that
a deployed reader pins both reads.

M7 (`m7_ci_lifecycle.rs`) follows one job from a branch push to its log while `main` changes up
to three times: rights of the pusher and of the log reader, declared secrets, the workflow, and
the agent's own reach. Two claims race, from five runners in two tenants, before and after the
deadline. Its guards call the real `acl::workflow` functions on parsed policies; its invariants
read only the facts that generated those policies. Exhaustive search visits 41,507 states:

- a job is consumed, and reported finished, at most once;
- a secret absent from the `main` read by the claim never reaches the workload;
- only the bound tenant and pool start the job, never after the deadline;
- what starts is the job that was dispatched, and every pusher reads all that its agent reads;
- a log is served only to a caller who can read the whole recorded scope on current `main`.

Removing any one of the six guards makes the matching invariant fail. Two windows stay reachable
and are checked as such, because they are not covered by the invariants above:

- a secret revoked between the claim's read of `main` and its database update is still delivered;
- an agent that gains a folder while its job runs may print it, although the log scope was
  recorded at dispatch.

Rust consumes all 40 schema-v1 scenarios (5 ACL, 12 periods, 10 projection, 13 push).
TypeScript consumes the 5 ACL scenarios with 45 probes and checks the human-only directory
projection. `ci_policy.json` and `merge_protection.json` (both schema v1) feed both languages:

- `web/lib/ci-formal.test.ts` drives the production dispatch, claim (with signed runner tokens) and
  log code. `web/lib/merge-protection.formal.test.ts` drives the production merge service.
- `formal/rust/tests/ci_conformance.rs` replays secret declarations, workflow edits, dispatch
  rights, claims and log views on `acl`. It composes the claim from `acl` primitives. It also
  enumerates 55,987 folders, every case variant of the workflow path and all edits of two small
  jobs, and checks the integrity of the merge cases.

**What decides in production.** The two languages do not have the same role:

- Live CI dispatch, claim and log access are authorized by the web service only, in
  `web/lib/ci-dispatch.ts`, `web/lib/ci-claim-service.ts` and `web/lib/ci-runs-service.ts`. All
  three include the workflow's own folder in the checked scope, and match every dispatch, claim
  and log vector.
- `server/crates/acl/src/workflow.rs` holds reusable Rust primitives. The gateway calls the
  workflow parser and `workflow_changed_secret_dirs` when it checks a push. No production request
  calls `can_identities_dispatch_job`, `job_log_scope_folders` or `caller_can_view_run`: they are
  tested on the same vectors, but passing them says nothing about the web code.
- M7 models the concurrent protocol with those Rust primitives as guards. It does not execute the
  web service, its SQL statements or its transactions.
- Secret declarations are refused by the gateway: at push, and when it loads the policy. The web
  service does not validate them again. It only refuses deposits from anyone who is not a human
  administrator of the closed folder.

No vector is pinned to a divergent production result. Agreement still covers only the listed cases.

**Model only.** The vectors replay the four v1 merge protection fields over the net diff. The model adds
`requiredApprovals`, `requireResolvedThreads` and the paths touched by each commit of the range.
Production has fields with the first two names, but applies them to every merge: they are not compared.
`expected_v1` holds the production answer for a v1 policy, and `generalized_protection_refines_v1` proves that
the general policy never allows a merge that v1 refuses. Until the history is examined in
production, a protected file changed and then reverted inside a pull request does not trigger
protection. Every gate, including approvals and threads, applies only to merges that touch a
protected path; the pattern `**` covers them all.

The engine suite also exercises Git object databases. The Web manifest test
discovers pages, route handlers and server actions, checks declarations and inspects the AST
for origin enforcement and direct content reads. It cannot establish runtime authorization.

## Live oracle protocol

Run `(cd formal/lean && lake exe eval-oracle)`. The process accepts one JSON object per line,
flushes one response per line, reports decoding errors as `{"error":"…"}` and exits on EOF.
Use normalized Git paths and unique entries. An ACL contains a `directory` array of
`{name,kind}` entries (`user` or `service`), a `groups` object mapping names to member arrays,
and a `perms` object keyed by directory (root is `""`). Each policy has `inherit`, a `grants`
map and a `files` map of basename to scopes with `inherit` and `grants`.

| Operation | Inputs besides `op` and `user` | Kernel evaluation |
| --- | --- | --- |
| `acl` | `acl`, `path` | `resolveDir` and `resolveFile` on the same path, `repoAdmins`, `matchesCompiled (compileAcl …)` |
| `periods` | `states` (ACLs or null), `path` | Zero-based `periodStart` before move masks, null for denial or invalid head |
| `projection` | `acl`, `tree` array of `{path,content}` | `filterTree` in input order |
| `push` | `base_acl`, `branch`, `default_branch`, `commits` | `checkPush` over each commit's `ops` array of `{path,kind}` and optional resulting `candidate` ACL |
| `ci_dispatch` | `acl`, `workflow_dir`, `job`, `trigger`, `identity`, `commits`, `provenance`, `truncated`, `approved`, `used_minutes`, `minute_limit` | `dispatch`, `jobScope`, and `canViewRun` for `user` |
| `ci_secret_dirs` | `old` and `new` job arrays (no `user`) | `changedSecretDirs` |
| `merge_protection` | one entry of `merges` in `merge_protection.json` (no `user`) | `evaluateMerge` and `evaluateV1` |

The six Proptest properties share one child process. Each runs 256 generated cases.
The push comparison assumes valid file formats, ordinary paths without collisions, and a
candidate matching the supplied edit. Reproduce failures using Proptest's regression seed.
A missing oracle binary is a test failure.
