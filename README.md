# git-acl / GitFacet

**A single company Git repository, where everyone only sees the folders they are entitled to.** git-acl is a gateway placed in front of the company's GitHub repository: each person clones, pulls and pushes with real `git`, but receives a filtered version of the repository (files, history and commit messages included), computed from permission files stored in the repository itself.

## The problem

Git ties every commit to the complete tree of the repository: you cannot hide a folder from someone without hiding the whole repository from them. The usual workarounds (multiplying repositories, `sparse-checkout`, `git filter-repo`) leak history or break the single tree. Notion or Google Drive can share per folder, but without atomic commits, real diffs or merges.

## How it works

```text
git (alice) ──HTTPS──▶ git-acl gateway ──▶ native facet engine ──▶ local Git objects
                         │                        │
                         ├─ identity              └──▶ upstream repository (GitHub)
                         ├─ permissions of the default branch
                         └─ push checks
```

1. **Permissions live in the repository.** `.org/users.yaml` is the closed list of people, `.org/identities.yaml` declares service accounts, `.org/groups/<name>.yaml` defines groups, and one `.permissions` per folder grants `read`, `write` or `admin` (`inherit: false` closes a folder). Admins of the root `.permissions` administer the repository. `@all` means every declared identity. Format: [`format-permissions`](openspec/specs/format-permissions/spec.md).
2. **One view per person, called a facet.** The Rust [`facet-engine`](server/README.md), built on the `gix` Git library, computes real Git commits that contain only what the person can read, and stores them on local disk. The rules and the content always come from the same upstream state, so a commit that closes a folder is never served with the old rules.
3. **History cut in time.** A folder shared at a given date only appears from that date on; a revoked folder also disappears from the history.
4. **Several branches, one source of rules.** People can create, update and delete branches. The default branch (`main`) alone decides who can read and write, on every branch. A branch that contains only hidden changes stays invisible.
5. **Checked pushes.** The gateway checks every changed path, replays the visible change on the complete repository without touching hidden folders, and writes it upstream. A refusal never reveals a hidden path.

Decisions: [native engine](docs/adr/ADR-021-materialized-facets-engine.md), [branches](docs/adr/ADR-024-main-governed-branches.md).

## What works today

| Feature | What it does |
|---|---|
| Pull requests | Native requests on the web, in `gfct` and through MCP. Only someone who can read **every** affected file sees the request. Merge protections (approval by someone else, green CI on chosen paths) are off by default. [Guide](docs/pull-requests.md) |
| CI | Jobs declared in `.gitfacet/ci.yaml` run in isolated virtual machines, on Fly Machines or in the customer's own GitHub organization. Secrets declared under `secrets.ci` can be set but never read back. [Decision](docs/adr/ADR-026-ci-secrets-and-isolated-runners.md) |
| `gfct` command line | Sign-in, clone, sync, pull requests and permission validation. [Manual](cli/README.md) |
| MCP connector | Lets an AI assistant work with a workspace using the signed-in person's own rights. [Details](web/README.md) |
| Webhooks | Signed requests to your server, sent only when the chosen service account and the admin who set them up can read everything the event touched. [Guide](docs/webhooks.md) |
| Audit log | Append-only record of team, CI, merge protection and webhook changes, for workspace admins. [Decision](docs/adr/ADR-032-scoped-webhooks-and-audit-log.md) |

### Not supported

- **Git LFS**: its endpoints answer 404, and a pointer file committed with ordinary Git is treated as a normal file.
- **Submodules and symbolic links**: a push that adds one is refused. The root `.permissions` can allow symbolic links that stay among the same readers ([ADR-029](docs/adr/ADR-029-intra-facet-symlinks.md)).
- **Readable secrets (`secrets.local`)**: the name is reserved and refused.
- **Service accounts on MCP**: they use Git and `gfct`.

GitHub remains the upstream source of truth. Anyone with direct access to that repository bypasses GitFacet, so restricting that access is the customer's responsibility.

## How it is verified

| Method | What it covers |
|---|---|
| Lean 4.36.0 | 62 theorems about a mathematical model of the rules, history, projection and pushes |
| Stateright | Every state of six bounded concurrency models (M1–M6): stale rules, tenant separation, push races, and so on |
| Kani | 22 bounded proofs that run on the Rust code itself |
| Conformance and Proptest | 40 shared scenarios, plus random comparisons between the Rust code and the Lean model |

These results do not prove the whole product: the YAML parser, Git, PostgreSQL, the web app and GitHub are trusted, not proven. Scope and limits: [`formal/README.md`](formal/README.md).

## Repository layout

| Folder | Contents |
|---|---|
| [`server/`](server/README.md) | Rust gateway: `crates/acl` (permissions), `crates/facet-engine` (filtered views), `crates/gateway` (`git-acl-gateway` binary) and pluggable `modules/` |
| [`formal/`](formal/README.md) | Lean model, bounded state exploration and conformance scenarios |
| [`cli/`](cli/README.md) | `gfct` CLI: sign-in, `git` credential helper, clone, sync and pull requests |
| `dist/` | Private production Docker image (Railway target) |
| [`tests/`](tests/README.md) | Suites: Phase 0 (historical josh reference), mock identity provider, end-to-end (E2E) |
| [`openspec/`](openspec/specs/README.md) | Canonical specifications (`openspec/specs/`) and change proposals (`openspec/changes/`) |
| [`docs/`](docs/README.md) | Decisions (ADR), architecture, archive |
| [`web/`](web/) | Unified Next.js public site and SaaS control plane, hosted on Railway at `https://gitfacet.com` |

## Signing in with `gfct`

```bash
brew install gitfacet/tap/gfct                # or: curl -fsSL https://gitfacet.com/install.sh | sh
gfct auth login --url https://git.acme.test
git clone https://git.acme.test/acme/company-brain.git
```

`gfct` reads the sign-in address advertised by the gateway (`/.well-known/oauth-protected-resource`, RFC 9728 standard), opens the company sign-in in the browser, keeps the token on the workstation (`~/.config/gitfacet/hosts.json`, readable by its owner only) and configures `git` to use it for that address only. Details: [`cli/README.md`](cli/README.md), [`cli`](openspec/specs/cli/spec.md) specification.

## Running locally

Point the gateway at a local bare repository. All variables: [`server/README.md`](server/README.md).

```bash
cd server
IDENTITY_PROVIDER=dev \
GITACL_REPO=acme/brain \
GITACL_UPSTREAM_URL=file:///tmp/upstream.git \
GITACL_CACHE_DIR=/tmp/git-acl-cache \
GITACL_STATE_DIR=/tmp/git-acl-state \
cargo run -p git-acl-gateway --no-default-features --features tenant-single,identity-dev,upstream-local-git

git clone http://claire:claire@127.0.0.1:8080/acme/brain.git   # in another terminal
```

With `IDENTITY_PROVIDER=dev`, the identity is the user name in the address, **without any verification**: reserved for local development and the E2E suite, never exposed.

For a self-contained Docker manual harness covering Sandbox, OIDC, and SaaS wiring, run `bash scripts/local-env/up.sh`. See [`scripts/local-env/README.md`](scripts/local-env/README.md) for modes, personas, reset, and teardown.

## End-to-end tests

```bash
tests/run.sh          # all suites
tests/e2e/run.sh      # E2E suite only
```

The E2E suite is **hermetic**: gateway built from `server/` and local upstream Git repository, all in containers, `dev` identity, no access to GitHub or to a real identity provider. Each scenario is checked on the client side and on the upstream repository side. Scenario catalog: [`tests/e2e/SCENARIOS.md`](tests/e2e/SCENARIOS.md); specification: [`banc-e2e`](openspec/specs/banc-e2e/spec.md).

## Deploying on Railway

Production runs on Railway with a **private Docker image** built from `dist/Dockerfile` (gateway with its native engine), never published to a public registry. Configuration: `IDENTITY_PROVIDER=oidc`, `OIDC_ISSUER`, `OIDC_AUDIENCES`, `ORG_DOMAIN`, `OIDC_CLI_CLIENT_ID`, `PUBLIC_URL`, `GITACL_REPO` and `GITACL_UPSTREAM_TOKEN` (GitHub service token), all as Railway variables. Traffic switches over when `/ready` answers 200. Decision: [ADR-004](docs/adr/ADR-004-packaging-docker-railway.md); specification: [`image-deployable`](openspec/specs/image-deployable/spec.md).

## Documentation

- [`docs/README.md`](docs/README.md): index and current status.
- [`openspec/specs/`](openspec/specs/README.md): expected behavior, source of truth.
- [`docs/adr/`](docs/adr/README.md): decisions and their rationale.
- [`docs/architecture-modules.md`](docs/architecture-modules.md): code architecture and pluggable modules.
- [`etdej/git-acl-demo`](https://github.com/etdej/git-acl-demo): demo repository (fictional company Acme).
- [GitHub issues](https://github.com/eltonio450/git-acl/issues): work tracking.
