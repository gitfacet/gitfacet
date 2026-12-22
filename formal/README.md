# GitFacet formal verification

[ADR-027](../docs/adr/ADR-027-formal-verification-architecture.md) and the
[OpenSpec change](../openspec/changes/add-formal-verification/) define the assurance boundary.

## Trusted Computing Base (TCB) & Scope Limitations

The following results depend on the input assumptions and the correctness of the systems that implement them.

| Evidence | Scope |
| --- | --- |
| Lean 4.36.0 | 62 audited theorems about the mathematical model of identity, ACL resolution, filter compilation, history, projection, DAG rewriting, filtered pulls and sequential push policy. Each theorem has its own premises. |
| Stateright | Exhaustive exploration within the declared finite state spaces of M1–M6. Hardened and negative-control protocols are models. |
| Kani | Bounded symbolic Rust proofs for individual harnesses in `acl`, `gitacl-core` and `gitfacet-engine`, subject to each harness's assumptions and unwind bounds. |
| Conformance | 40 generated scenarios and live randomized comparisons with the compiled Lean `eval-oracle` link the model to code. Agreement on tested inputs does not establish equivalence for all inputs. |

**Shared metadata assumption.** In `GitFacet/DagEngine.lean`, commit messages, author names
and emails, timestamps, and commit DAG topology are assumed shared. A projection may preserve
information in those fields. Hiding a path does not redact its name from a commit message.

**Unproven TCB.** Production relies on the YAML parser (`yaml-serde`), Git object and pack
plumbing (`gix` and `git` subprocesses), PostgreSQL, Better Auth, runtime caches, the Axum HTTP
router and TLS, HMAC middleware, the Next.js `web/` BFF and the GitHub upstream API. The Lean
kernel checker, compiler, JSON adapters, test generators and toolchains also have distinct trust
roles. Deployment configuration, side channels and resource exhaustion need separate review.
**End-to-end confidentiality is therefore not mathematically proven.**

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

## Model and implementation checks

The standalone Cargo workspace imports production crates by path. M1–M4 cover freshness,
tenant separation, advertisement expiry and push races. M5a explores six events, two fetch
slots and three tenant/repository keys. Purging one key must leave both its same-tenant
neighbor and a different tenant's namesake repository unchanged. In-flight publication
requires the matching generation. M5b checks nonce replay under bounded capacity. M6
compares pinned and unpinned tree/blob reads. A passing pinned model is no guarantee that
a deployed reader pins both reads.

Rust consumes all 40 schema-v1 scenarios (5 ACL, 12 periods, 10 projection, 13 push).
TypeScript consumes the 5 ACL scenarios with 45 probes and checks the human-only directory
projection. The engine suite also exercises Git object databases. The Web manifest test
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

The four Proptest properties share one child process. Each runs 256 generated cases.
The push comparison assumes valid file formats, ordinary paths without collisions, and a
candidate matching the supplied edit. Reproduce failures using Proptest's regression seed.
A missing oracle binary is a test failure.
