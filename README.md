# git-acl / GitFacet

**A single company Git repository, where everyone only sees the folders they are entitled to.** git-acl is a gateway placed in front of the company's GitHub repository: each person clones, pulls and will push with real `git`, but receives a filtered version of the repository (files, history and commit messages included), computed from permission files stored in the repository itself.

## The problem

Git ties every commit to the complete tree of the repository: you cannot hide a folder from someone without hiding the whole repository from them. The usual workarounds (multiplying repositories, `sparse-checkout`, `git filter-repo`) leak history or break the single tree. Notion or Google Drive can share per folder, but without atomic commits, real diffs or merges.

## How it works

```text
git (alice) ──HTTPS──▶ git-acl gateway ──address pinned @H + filter──▶ hardened josh-proxy ──▶ upstream repository (GitHub)
                         │
                         ├─ identity    : who is this? (dev or OIDC)
                         ├─ permissions : .org/ and **/.permissions read at commit H
                         └─ view        : josh filter specific to alice, history cut at her grants
```

1. **Permissions live in the repository.** `.org/users.yaml` (required directory of people; `admin: true` marks the super-admins), `.org/groups/<name>.yaml` (groups) and one `.permissions` per folder (`read`, `write`, `admin`; `inherit: false` to close a folder). `@all` means any signed-in person. Format: [`format-permissions`](openspec/specs/format-permissions/spec.md).
2. **One view per person.** [josh-proxy](https://github.com/josh-project/josh) computes a chain of valid Git commits that contains only what the person can read. The gateway reads the head `H` and the rules at that same commit, then serves the view pinned on `H`: a commit that closes a folder is never served with the old rules.
3. **History cut in time.** A folder shared at a given date only appears from that date on; a revoked folder also disappears from the history.
4. **A single branch, `main`.** No other branch or tag is served.
5. **Controlled push** (specified, not built yet: every push answers 403 today). Each refusal reads `remote: git-acl: refusé : <path> : <code> : <explanation>`, without ever revealing a hidden path.

## Repository layout

| Folder | Contents |
|---|---|
| [`server/`](server/README.md) | Rust gateway: `crates/acl` (permissions, pure) and `crates/gateway` (`git-acl-gateway` binary) |
| [`cli/`](cli/README.md) | `gfct` CLI: sign-in and `git` credential helper |
| `dist/` | Private production Docker image (Railway target) |
| [`tests/`](tests/README.md) | Suites: Phase 0 (josh alone), mock identity provider, end-to-end E2E |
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

josh-proxy must be **hardened** (three `uploadpack.allow*SHA1InWant` settings set to `false`); otherwise the gateway refuses to start. Full commands: [`server/README.md`](server/README.md).

```bash
IDENTITY_PROVIDER=dev GITACL_REPO=etdej/git-acl-demo GITACL_JOSH_URL=http://127.0.0.1:8000 cargo run -p git-acl-gateway
git clone http://claire:claire@127.0.0.1:8080/etdej/git-acl-demo.git
```

With `IDENTITY_PROVIDER=dev`, the identity is the user name in the address, **without any verification**: reserved for local development and the E2E suite, never exposed.

V1 boundaries are explicit. Service accounts and autonomous agents use Git and `gfct`, not the MCP connector. Git LFS is unsupported: LFS endpoints return 404 and a pointer committed through ordinary Git is treated as a normal file. GitHub remains the upstream source of truth, and direct upstream access is the customer's responsibility.

For a self-contained Docker manual harness covering Sandbox, OIDC, and SaaS wiring, run `bash scripts/local-env/up.sh`. See [`scripts/local-env/README.md`](scripts/local-env/README.md) for modes, personas, reset, and teardown.

## End-to-end tests

```bash
tests/run.sh          # all suites
tests/e2e/run.sh      # E2E suite only
```

The E2E suite is **hermetic**: gateway built from `server/`, hardened josh-proxy and local upstream Git repository, all in containers, `dev` identity, no access to GitHub or to a real identity provider. Each scenario is checked on the client side and on the upstream repository side. Catalog of the 72 scenarios: [`tests/e2e/SCENARIOS.md`](tests/e2e/SCENARIOS.md); specification: [`banc-e2e`](openspec/specs/banc-e2e/spec.md).

## Deploying on Railway

Production runs on Railway with a **private Docker image** built from `dist/Dockerfile` (gateway + hardened josh-proxy), never published to a public registry. Configuration: `IDENTITY_PROVIDER=oidc`, `OIDC_ISSUER`, `OIDC_AUDIENCES`, `ORG_DOMAIN`, `OIDC_CLI_CLIENT_ID`, `PUBLIC_URL`, `GITACL_REPO` and `GITACL_UPSTREAM_TOKEN` (GitHub service token), all as Railway variables. Traffic switches over when `/ready` answers 200. Decision: [ADR-004](docs/adr/ADR-004-packaging-docker-railway.md); specification: [`image-deployable`](openspec/specs/image-deployable/spec.md).

## Documentation

- [`docs/README.md`](docs/README.md): index and progress status.
- [`openspec/specs/`](openspec/specs/README.md): expected behavior, source of truth.
- [`docs/adr/`](docs/adr/README.md): decisions and their rationale.
- [`docs/architecture-modules.md`](docs/architecture-modules.md): code architecture and pluggable modules.
- [`etdej/git-acl-demo`](https://github.com/etdej/git-acl-demo): demo repository (fictional company Acme).
- [GitHub issues](https://github.com/eltonio450/git-acl/issues): work tracking.
