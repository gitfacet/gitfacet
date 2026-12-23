# Threat model — GitFacet / git-acl

Status: December 9, 2026, audited commit `e22268e` (`main` branch). Wave 1: audit and specification, no code modified.

This document says what must be protected, against whom, and where the trust boundaries lie. The defects found are in [`audit-findings.md`](audit-findings.md) (`SEC-xx` references), the fixes in [`remediation-plan.md`](remediation-plan.md).

## 1. Vocabulary

| Term | Meaning |
|---|---|
| Gateway | The `git-acl-gateway` binary (`server/crates/gateway`). Sole entry point for `git` clients. |
| josh-proxy ("josh") | Third-party server that computes a filtered view of a Git repository. It holds a complete copy of the repository. |
| Upstream | The complete Git repository (GitHub in production). |
| Head H | The latest commit of `main` in the upstream at the time of the request. |
| Filter | The josh expression that describes what an identity is allowed to see. Computed by the gateway, never provided by the client. |
| Identity token | Token signed by the company identity provider (OpenID Connect standard, "OIDC"). JWT format: three base64 blocks, one of which is a signature. |
| JWKS | List of the issuer's public keys, used to verify the signature of tokens. |
| Tenant | A customer organization and its repositories, in the hosted offering. "Multi-tenant": several tenants on the same service. |
| Single-tenant OSS | The distributed Docker image: one instance serves a single repository of a single organization. |
| Multi-tenant SaaS | The planned hosted offering: `https://git.gitfacet.com/<org>/<repo>.git`, several organizations on the same instance. |
| GitHub App | Public GitHub application `gitfacet` that each customer installs on their repositories. An "installation" is identified by a number (`installation_id`). |
| CI/CD | The GitHub Actions automations that test (`ci.yml`), run live E2E (`cd-e2e-live.yml`) and deliver SaaS (`cd-saas.yml`). |
| DoS | Denial of service: making the service unavailable. |

## 2. Sensitive assets

| No. | Asset | Where it lives | Consequence of a compromise |
|---|---|---|---|
| A1 | Hidden content of the repository (files, folder names, history outside the access period) | Upstream; josh cache (`/tmp/josh-data`); temporary push repositories (`<state_dir>/pushes/*`); rules repository (`<state_dir>/acl.git`) | Leak of confidential data: this is the product's promise. |
| A2 | Integrity of `main` and of the rules (`.permissions`, `.org/`) | Upstream | Privilege escalation, overwriting of hidden folders, sabotage. |
| A3 | Upstream service token (`GITACL_UPSTREAM_TOKEN`, tomorrow GitHub App installation tokens) | Environment variables of the gateway and of josh; RAM | Read and write of the whole repository, outside any control. |
| A4 | User tokens (identity token, refresh token) | `~/.config/gitfacet/hosts.json` on the workstation; `Authorization` header on the gateway | Impersonation of a person until expiry (one hour in V1), longer with the refresh token. |
| A5 | Deployment pipeline secrets (`RAILWAY_TOKEN`, `GITHUB_TOKEN` token with write access to `main`) | GitHub Actions | Takeover of production and of all the other assets. |
| A6 | Web secrets (`INTERNAL_API_SECRET`, Clerk secret key, Postgres database URL, tomorrow the GitHub App private key and webhook secret) | Vercel and Railway variables | Issuance of GitHub tokens for all tenants. |
| A7 | Identity verification key (issuer JWKS) and identity configuration (`OIDC_*`, `ORG_DOMAIN`) | Gateway memory; environment variables | Acceptance of fake tokens. |
| A8 | Availability of the gateway and of josh | Container | Nobody can clone or push anymore. |
| A9 | Tenant ↔ repository ↔ GitHub installation association | Postgres (`workspaces`, `workspace_repos`) | One tenant reads or writes another's repository. |
| A10 | Logs | Container standard output, host | Leak of hidden folder names, internal addresses, or even tokens. |

## 3. Actors

| Actor | What they have | What they want |
|---|---|---|
| Anonymous on the Internet | The gateway address | Read a repository, bring the service down, guess which repositories exist. |
| Holder of an account at the issuer, outside the organization | A valid identity token, signed by the right issuer | Impersonate a member. |
| Member without rights or read-only | A valid identity, zero or few rights | Read a hidden folder, write outside their rights, cause an outage. |
| Member with write right or admin of a folder | Right to write somewhere | Obtain hidden content elsewhere, block others. |
| Former member | An old clone, the identifiers (SHA) of objects they saw, a token not yet expired | Keep reading. |
| Malicious tenant (SaaS) | A legitimate account in their own organization | Read, write or detect another organization's repository. |
| External contributor (public project repository) | The right to open a pull request (PR) from a fork | Get their code executed by the deployment pipeline. |
| Network neighbor | Another container or service on the same private network | Talk directly to josh or to the web internal route. |
| Local user of the workstation or of the host machine | A Unix account on the same machine | Read `hosts.json`, booby-trap `/tmp`. |
| Compromised dependency | A GitHub action, an npm package, a base image | Steal the CI secrets or settle into the image. |

Not considered attackers: the instance operator (they already have all the secrets), GitHub, the identity provider, the host.

## 4. Trust boundaries

### 4.1 Single-tenant OSS (distributed image)

```text
[user workstation]             [git-acl container]                                   [third parties]
 git + gfct  ──F1: HTTPS──▶  gateway ──F2: local HTTP──▶ josh-proxy ──F3: HTTPS──▶ GitHub
 hosts.json                    │   ▲                          complete cache
     │                         │   └─F4: git as a subprocess (temporary repositories)
     └────F5: HTTPS───────────────────────────────────────────────────────────────▶ OIDC issuer
                               └─F5: HTTPS (discovery, JWKS)───────────────────────▶ OIDC issuer
```

| Boundary | What crosses it | Rule |
|---|---|---|
| F1 client → gateway | URL path, headers, Git body (advertisement, object request, pushed pack), token | **Everything is hostile.** Nothing the client sends may enter the josh address, a command argument or a file name. |
| F2 gateway → josh | Address `/<repository>.git@<H><filter>.git`, service token | The gateway is josh's only legitimate client. josh has no access control of its own: anyone who talks to it with the service token reads everything. |
| F3 josh → upstream | Service token | Outbound only, to the configured host, without redirects. GitHub remains authoritative for history and accepted writes. |
| F4 gateway → `git` | Git objects received from a client, trees, path names | Pushed objects are hostile: path names, symbolic links, identifiers of objects absent from the pack, sizes. Pre-existing upstream symlinks, submodules and unsafe filenames are outside gateway scope. |
| F5 → OIDC issuer | Discovery, JWKS | HTTPS required; responses bounded in size and time; the issuer is trusted to say *who*, never to say *which rights*. |

Point of attention: in all-in-one mode, josh listens on **all** the container's interfaces (`[::]:18000`, measured), not only locally. F2 is therefore an internal boundary only if the container network is closed (SEC-16).

### 4.1.1 Thin-gateway boundary and upstream source of truth

The configured Git remote is the gateway. A customer who leaves a direct GitHub remote, grants a user direct GitHub access, or disables the upstream branch ruleset has chosen to bypass the gateway and is responsible for the resulting exposure. The gateway does not claim to control GitHub access outside its configured remote. When an upstream secret is exposed, rotation follows the standard GitHub practice for that credential type, including revocation and replacement of the affected token or installation secret.

GitHub's upstream history and its signed commits are the source of truth. Verification of GPG or SSH signatures, historical GDPR author scrubbing, and any attempt to rewrite upstream history for those purposes are outside V1. Governance is expressed by Git files (`.permissions` and `.org/`); V1 has no in-product approval-workflow layer. Operator and read audit logs, response metadata, and indirect side-channel leakage follow the GitHub baseline rather than a stronger product-specific guarantee.

### 4.2 Multi-tenant SaaS (target, partly unwritten)

```text
[tenant A] ─┐                          ┌─ josh A (cache A) ─┐
            ├─F1─▶ gateway ──F6────────┤                    ├─F3─▶ GitHub (installations A, B)
[tenant B] ─┘        │                 └─ josh B (cache B) ─┘
                     │F7 (shared secret)
                     ▼
                web Next.js (Vercel) ──F8──▶ Postgres, Clerk
                     ▲
                     └──F9── GitHub (webhooks, App installation callback)
```

| Boundary | What crosses it | Rule |
|---|---|---|
| F6 between tenants, inside the gateway | Rules and view caches, advertisement table, temporary repositories, josh processes, GitHub tokens in memory | **Every cache key and every path on disk starts with the tenant identifier.** One josh per tenant, never shared. |
| F7 gateway → web (`/api/internal/repo-token`) | Requested repository, identity; in return, tomorrow, a GitHub token | The route is on the Internet (Vercel). The shared secret alone is not enough (SEC-07). |
| F8 web → Postgres / Clerk | Membership of an organization, repository ↔ installation association | The database is the source of truth for "who owns which repository". A wrong row = leak between tenants. |
| F9 GitHub → web | Webhooks, `installation_id` parameter on the installation callback | **An `installation_id` received as a URL parameter is never a proof.** A webhook is only trusted if its signature is valid (SEC-09). |

### 4.3 Build pipeline

```text
PR (fork) ──▶ ci.yml (read-only) ──workflow_run──▶ cd-e2e-live.yml (read-only, live E2E)
                         └──────────────────────▶ cd-saas.yml (staging → production)
```

Rule: the code of a PR is never executed by a workflow that holds a write right or a secret. It is not upheld today (SEC-01).

## 5. Exposure surface

| Entry point | Authentication | Exposed to | Related findings |
|---|---|---|---|
| `GET /<repository>.git/info/refs?service=git-upload-pack` and `git-receive-pack` | Basic (identity token as password) | Internet | SEC-02, 08, 11 |
| `POST /<repository>.git/git-upload-pack` | Basic | Internet | SEC-05, 13 |
| `POST /<repository>.git/git-receive-pack` | Basic | Internet | SEC-03, 04, 14, 15 |
| `GET /`, `HEAD /` (gateway origin) | None | Internet | — |
| `GET /healthz` | None | Internet | — |
| `GET /ready` | None; triggers a call to josh | Internet | SEC-12 |
| `GET /.well-known/oauth-protected-resource` | None; publishes the issuer and the CLI client | Internet | SEC-26 |
| Any other gateway path | 404 before authentication | Internet | SEC-11 |
| josh-proxy, port 18000 | The upstream's, relayed | Container network | SEC-16 |
| `POST /api/internal/repo-token` (web) | Shared secret in a header | Internet | SEC-07 |
| Web pages (`/`, `/git-token`) | Clerk session, page by page | Internet | SEC-24 |
| `/api/github/webhook` (to be written) | HMAC signature | Internet | SEC-09 |
| Local `gfct` callback (`127.0.0.1:<random port>`) | Random `state` | Processes and web pages of the workstation | SEC-27 |
| `~/.config/gitfacet/hosts.json` | File permissions | Local accounts of the workstation | SEC-27 |
| GitHub Actions workflows | GitHub repository rights | Contributors, forks | SEC-01, 06, 23 |

## 6. Properties to uphold

Each property is testable; the right-hand column refers to the planned test in `tests/e2e/run-security.sh` (see the remediation plan).

| No. | Property | Test |
|---|---|---|
| P1 | An identity receives **no object** (file, tree, commit) outside its view, neither through a clone, nor through a direct request for an identifier, nor through a push. | T-SHA-*, T-PUSH-01 |
| P2 | An identity learns **neither the name nor the existence** of a path, group or repository it does not see: same codes, same messages. | T-URL-*, T-FUITE-* |
| P3 | No client data enters the josh address or the filter. | T-URL-*, T-FILTRE-* |
| P4 | A token is accepted only if it is RS256-signed by a key of the configured issuer, intended for this gateway, not expired, and if it designates **unambiguously** a person of the organization. | T-JWT-* |
| P5 | A push only modifies what the identity is allowed to write; hidden trees stay byte-for-byte identical. | existing suites + T-PUSH-* |
| P6 | No request, even authenticated, can consume more than a bounded amount of memory, disk, time and processes. | T-DOS-* |
| P7 | No secret (A3, A4, A6) appears in an HTTP response, a log, a command line or an image layer. | T-FUITE-* |
| P8 | The container runs read-only, without privileges, under a non-root account. | T-CONT-* |
| P9 | In `dev` identity mode, the gateway is never reachable from outside the local machine. | T-DEV-01 |
| P10 | (SaaS) No state is shared between two tenants; a tenant cannot link a repository or an installation it does not administer. | design requirements |
| P11 | An external contributor's code is never executed with a secret or a write right. | static check of the workflows |

## 7. Main threats per boundary

| Boundary | Threat | Status |
|---|---|---|
| F1 | Injection into the josh address (double encoding, `..`, carriage return, `@<sha><filter>.git`) | **Upheld**: exact route on the raw path, no client data reused. |
| F1 | Request for a hidden object by its identifier | **Upheld** on the read side (hardened josh, checked at startup and on each advertisement). **Not upheld on the push side**: SEC-03. |
| F1 | Fake token (`alg: none`, HS256, unknown key) | **Upheld.** |
| F1 | Valid token of a person outside the organization | **Not upheld** in the default Clerk profile: SEC-02. |
| F1 | Stolen then replayed token | One-hour window, token not bound to the gateway: SEC-08. |
| F1 | Memory exhaustion, slow connections, burst of pushes | **Not upheld**: SEC-04, 05, 15. |
| F2 | Direct access to josh | Depends on the network: SEC-16. |
| F4 | Symbolic link, submodule, `.gitmodules` in a push | **Upheld.** Links are refused by default; with `symlinks: intra-facet` in the root `.permissions`, only links whose every hop is readable by all readers of the link, and links straight to a folder of regular files that has exactly the same readers at any depth ([ADR-029](../adr/ADR-029-intra-facet-symlinks.md)). |
| F4 | Object referenced but absent from the pack | **Not upheld**: SEC-03. |
| F4 | Path name the filter cannot write | Lasting outage: SEC-14. |
| F5 | Huge or slow JWKS response, burst of unknown `kid` | 30 s delay and 5 s timeout in place; size not bounded: SEC-22. |
| F6 | Cache or temporary repository shared between tenants | **Not designed**: SEC-10. |
| F7 | Shared secret stolen or guessed | SEC-07. |
| F9 | Linking a GitHub installation belonging to someone else | **Not designed**: SEC-09. |
| Build | Code of a fork executed with write access to `main` | **Not upheld**: SEC-01. |
| Build | Third-party action or tool replaced upstream | SEC-06. |

## 8. Assumptions

If one of them falls, the model must be revisited.

1. **TLS at the front.** The gateway listens in HTTP; a trusted front end (Railway, load balancer) terminates HTTPS. Without it, tokens travel in clear text.
2. **Honest issuer.** The identity provider signs truly verified emails and protects its keys.
3. **Honest upstream.** GitHub serves the right repository; the service token only has access to the served repository (fine-grained token or installation token limited to one repository).
4. **Honest host.** The host and the container engine are not attackers; environment variables are confidential there.
5. **Linear history on `main`.** The cut in time is only safe without merges (measured in Phase 0).
6. **`main` only.** No other branch or tag is served or accepted.
7. **Single-user workstation.** `gfct` protects its files against other Unix accounts, not against malware launched by the user themselves.
8. **Project repository soon public.** The generic image is announced as open source (issue #12): the workflows must withstand PRs from forks right now.
9. **Single-domain identity.** The identity is the part of the email before `@` (ADR-006, point 5, still open). This assumption is the direct cause of SEC-02; it does not survive multi-tenancy.

## 9. Accepted or out-of-scope risks

| Topic | Position |
|---|---|
| A member keeps what they have already cloned after a revocation | Accepted: inherent to Git. Only new content is protected. |
| A token stays valid until its expiry after someone leaves | Accepted if the duration is short; one hour in V1. Removing the identity from `.org/` or revoking its service-account directory entry takes effect on the next request. |
| Identifier of a hidden file guessable by whoever knows its exact content | Accepted on read (confirming content one already has teaches nothing else); **refused** when it allows obtaining the file (SEC-03). |
| Fine side channels (response size, view computation time) | Baseline follows GitHub behavior; V1 does not promise elimination of indirect side channels. |
| Git LFS | Unsupported in V1. LFS endpoints return 404 and pointer files are ordinary Git files. |
| Pre-existing symlinks, submodules and unsafe filenames | Outside gateway scope for content already present in the upstream history. Newly pushed instances remain subject to the push checks. |
| Compromise of GitHub, Clerk, Railway or Vercel | Out of scope. |
| Internal defects of josh-proxy | Tracked through version monitoring and image scanning (CI gates), not by auditing its code. |

## Web rate limits

**Trust boundary.** Only the Railway web service enables `GITFACET_TRUST_RAILWAY_PROXY=1`.
The [public ingress](https://docs.railway.com/networking/public-networking/specs-and-limits)
must overwrite `X-Real-IP` with the remote peer. Do not expose the web listener directly or
forward arbitrary headers through private services. Ignore `X-Forwarded-For`. Accept a single
`CF-Connecting-IP` only behind a peer in the [Cloudflare network list](https://api.cloudflare.com/client/v4/ips).
Review the snapshot in `web/lib/client-ip.ts` when these ranges change. Treat mapped IPv4
addresses as IPv4, group IPv6 clients by /64 and use one shared bucket when no trusted
address is available. The public auth router and server calls replace the internal IP header
before Better Auth sees it. IP addresses are never an authorization decision.

| Surface | Allowance | Scope |
| --- | --- | --- |
| `POST /api/oauth/token` (service accounts) | 1,200/minute, then 300/minute | Address, then parsed client ID |
| `POST /api/forms` from request access | 50/10 minutes | Address, valid submissions |
| `POST /api/forms` from pricing | 50/hour | Address, valid submissions |

Better Auth applies ten times each built-in or plugin request allowance, per address
and normalized route under `/api/auth`. Its window runs from the last allowed attempt.
This does not change how long codes are valid or the number of guesses allowed per code.

| Auth route | Allowance |
| --- | --- |
| Sign-in, sign-up, password or email change (except email OTP routes) | 30/10 seconds |
| Email OTP, verification email and password reset requests | 30/minute |
| `/device` (user code verification) | 50/30 minutes |
| `/oauth2/register`, `/oauth2/client/rotate-keys` | 50/minute each |
| `/oauth2/token` | 200/minute |
| `/oauth2/authorize`, `/oauth2/revoke` | 300/minute each |
| `/oauth2/userinfo` | 600/minute |
| `/oauth2/introspect` | 1,000/minute |
| Default for other auth routes | 1,000/10 seconds |

The web service serializes increments per key in Postgres. `web_rate_limits` stores a
domain-separated HMAC-SHA256 digest using `BETTER_AUTH_SECRET`, a count and an expiry.
Rotating that secret starts fresh counters. Expired entries are reusable immediately and
pruned in batches under traffic. The limiter logs only event, scope, storage and delay.
A refusal returns HTTP 429, `Retry-After` in seconds and `Cache-Control: no-store`.

When Postgres fails, each process falls back to at most 10,000 entries and retries shared
storage after five seconds. New keys are refused at capacity. Local allowances are independent
of previous database counts and other replicas and disappear on restart. A shared NAT can
combine unrelated users. These limits do not bound distributed traffic, outbound email,
resource creation or Git gateway work. The DNS-only Git hostname bypasses Cloudflare.
