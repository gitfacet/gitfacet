# Google Workspace OIDC deployment design

Status: design proposal for issue #14, audited December 13, 2026. This document is documentation-only. It does not add OpenTofu, Railway, Cloud Run or GitHub Actions code.

The recommendation is **Railway first**, using the existing declarative Railway and OpenTofu path, with Cloud Run retained as a measured alternative. Antoine should confirm the target, image digest and sizing before any files under `infra/**` or `.github/workflows/**` are changed.

## 1. Scope and prerequisites

The deployment serves one fixed GitHub repository through the generic GitFacet gateway. It has no application database and does not fork the open-source core. The upstream repository remains the source of truth for permission files, including the required `.org/users.yaml` directory.

Required prerequisites are:

1. Issue #12's generic multi-architecture image is published and addressed by an immutable digest. Use a reference such as `ghcr.io/gitfacet/gitfacet-server@sha256:<immutable-digest>`. Until the public image is selected, the same contract can use the private release image `ghcr.io/gitfacet/gitfacet-gateway-oss@sha256:<digest>`. A tag such as `latest` is never a deployment input.
2. Issue #68 wires the single-tenant binary to `JoshPool` with `JOSH_POOL_MAX_WORKERS=1`. The current binary uses `StaticJosh`. The target name in issue #14, `StaticWorkspaceResolver`, corresponds to the current `SingleTenantResolver` in [`server/modules/tenant-single/src/lib.rs`](../../server/modules/tenant-single/src/lib.rs).
3. Once #68 is complete, the generic image will combine the OIDC provider, single-tenant resolver, GitHub upstream module, policy-josh and `JoshPool` integration. It keeps hardened josh settings and a non-root runtime.
4. The Google Workspace issuer, OAuth client, service-account behavior and a test Workspace are available for live smoke tests.

```text
git / gfct
    │ HTTPS, Basic username + OIDC token password
    ▼
gateway image, one fixed tenant
    │ loopback only, pool max workers = 1
    ▼
hardened josh-proxy + persistent or ephemeral cache
    │ GitHub App installation token or repository-scoped token
    ▼
GitHub upstream repository, main protected by ruleset D30
```

The gateway receives identity metadata only. It never forwards the user's OIDC token to josh or GitHub. The upstream credential is held by the deployment and is passed only to the upstream backend.

## 2. Generic image reuse and configuration

The specialization is declarative configuration around one pinned image.

| Concern | Deployment value |
|---|---|
| Image | One exact OCI digest promoted from staging to production |
| Tenant | One fixed repository, current `SingleTenantResolver` / target `StaticWorkspaceResolver` |
| Identity | `IDENTITY_PROVIDER=oidc` and Google issuer |
| Josh | `JoshPool` with `JOSH_POOL_MAX_WORKERS=1` after #68 |
| State | No database. Rules are read from the upstream repository at the served head |
| Cache | Railway persistent volume at `/cache/josh` (requires #68 + single-replica deploy and updating `openspec/specs/image-deployable/spec.md`, whose pre-#68 OSS rule expects stateless multi-instance scaling) or Cloud Run writable `/tmp` |
| Secrets | Platform secret store only. Never in the image, repository or workflow logs |
| Core | Unmodified OSS gateway and CLI modules |

Set `GITACL_REPO` (or supported `GITHUB_REPO` fallback) and `GITACL_BRANCH=main`. Prefer `GITACL_REPO` in new manifests. Use `GITACL_UPSTREAM_TOKEN` with `GITACL_UPSTREAM_USER=x-access-token` for upstream access. `GITHUB_TOKEN` is a compatibility fallback.

The cache is an optimization. Losing it causes a slower rebuild, never a permissions decision based on stale local data. The authoritative directory and permissions remain in GitHub.

## 3. Google Workspace OIDC configuration

### 3.1 Exact gateway variables

```dotenv
IDENTITY_PROVIDER=oidc
OIDC_ISSUER=https://accounts.google.com
ORG_DOMAIN=example.com
PUBLIC_URL=https://git.example.com
OIDC_AUDIENCES=https://git.example.com,<google-cli-client-id>
OIDC_CLI_CLIENT_ID=<google-cli-client-id>
OIDC_CLI_CLIENT_SECRET=<non-confidential-desktop-client-secret>
GITACL_REPO=gitfacet/company-repo
GITACL_BRANCH=main
GITACL_UPSTREAM_USER=x-access-token
GITACL_UPSTREAM_TOKEN=<repository-scoped-token-or-installation-token>
JOSH_POOL_MAX_WORKERS=1
```

The six Google-facing variables are `OIDC_ISSUER`, `ORG_DOMAIN`, `PUBLIC_URL`, `OIDC_AUDIENCES`, `OIDC_CLI_CLIENT_ID` and `OIDC_CLI_CLIENT_SECRET`. `IDENTITY_PROVIDER` and the upstream variables are deployment invariants around them.

- `OIDC_ISSUER` is exactly `https://accounts.google.com`.
- `ORG_DOMAIN` is the lower-case Workspace domain used for human accounts and Google's `hd` claim. It is defense in depth. Membership still comes from `.org/users.yaml`.
- `PUBLIC_URL` is the canonical HTTPS origin with no path. It is the resource URL advertised by OIDC discovery for human ID-token flows. It is not a service-account token audience.
- `OIDC_AUDIENCES` is a comma-separated allowlist checked for human ID tokens, including the CLI client ID. Together with `PUBLIC_URL`, it configures the human ID-token and OIDC-discovery flow. Machine tokens (`sub` beginning with `mch_`) return before the audience check, and the JWTs minted for them do not carry an `aud` claim. Service accounts do not use the MCP connector in V1.
- `OIDC_CLI_CLIENT_ID` is the public OAuth client used by `gfct auth login` with PKCE and a loopback callback.
- `OIDC_CLI_CLIENT_SECRET` is only for a Google desktop client whose secret is non-confidential. The gateway publishes it in RFC 9728 discovery. Do not put a confidential web-client secret here.
- `OIDC_MAX_LIFETIME_SECS` defaults to 3,600 seconds in the current OIDC module. Longer test lifetimes must be explicit and documented.
- `OIDC_ORG_ID` is not used for Google Workspace and should remain unset.

The current variable names and endpoint behavior are implemented in [`server/modules/identity-oidc/src/lib.rs`](../../server/modules/identity-oidc/src/lib.rs) and documented in [`dist/git-acl.example.env`](../../dist/git-acl.example.env) and [`dist/railway/README.md`](../../dist/railway/README.md). The canonical [`identite` specification](../../openspec/specs/identite/spec.md) uses the required directory and the one-hour V1 lifetime.

### 3.2 RFC 9728 discovery

```sh
curl --fail --silent --show-error \
  "$PUBLIC_URL/.well-known/oauth-protected-resource" | jq .
```

The response must contain `resource` equal to `PUBLIC_URL`, `authorization_servers: ["https://accounts.google.com"]`, `gitfacet_cli_client_id` equal to `OIDC_CLI_CLIENT_ID`, and the non-confidential CLI secret when configured. It is unauthenticated. `gfct auth login --url "$PUBLIC_URL"` consumes it, runs authorization-code PKCE, binds the credential helper to this origin and stores no token in Git configuration.

### 3.3 Google OAuth and keyless agent credentials

Create an OAuth client suitable for the CLI loopback callback `http://127.0.0.1:<random-port>/callback`. Keep its redirect and consent settings aligned with the advertised client ID.

Agents use keyless service-account credentials. No JSON key is exported or mounted:

```sh
gcloud auth print-identity-token \
  --audiences="$PUBLIC_URL" \
  --include-email
```

The token must carry issuer `https://accounts.google.com`, one audience equal to `PUBLIC_URL`, a verified email ending in `.gserviceaccount.com`, and a stable `sub`. Limit the service account in Google Cloud IAM to its job or workload.

### 3.4 Directory binding rules

The required directory is version 2. Bind authorization to issuer and subject, not to a mutable email.

```yaml
version: 2
users:
  antoine:
    admin: true
    iss: https://accounts.google.com
    sub: "google-sub-for-antoine"
    email: antoine@example.com
  release-bot:
    admin: false
    iss: https://accounts.google.com
    sub: "google-sub-for-release-bot"
    email: release-bot@project.iam.gserviceaccount.com
```

Rules:

1. Names are lower-case identifiers and every name cited in groups or `grants` is declared.
2. Each entry has `sub` or a pending-link `email`. Once known, keep both for reviewability.
3. The pair (`iss`, `sub`) is the stable binding. Email is only the initial-link and audit hint.
4. At least one entry has `admin: true`. There is no effective `.org/admins.yaml`.
5. An identity absent from the directory receives 403, including when `@all` appears in a permission file.
6. Only repository super-admins may change the directory.
7. Service-account email addresses may be `*.gserviceaccount.com`, but the directory key must satisfy repository name rules. Do not use an `agent-` key under the current strict member model.

**Implementation gate.** The current [`identity-oidc` module](../../server/modules/identity-oidc/src/lib.rs) applies `ORG_DOMAIN` to every verified email and would reject a service-account email while `ORG_DOMAIN=example.com`. Deployment therefore requires a reviewed code change that recognizes a Google service account as an explicitly declared directory identity while retaining Workspace-domain and `hd` checks for human accounts. Do not work around this by omitting `ORG_DOMAIN`. The agent-token smoke test in section 8 is a release gate.

## 4. Upstream access and main protection

Use a GitHub App installation token where the App lifecycle is available. Scope the installation to the single repository and grant only:

- Repository metadata read.
- Contents read and write for the one protected repository.
- No organization administration, Actions secrets, workflow write, issue administration or pull-request write unless separately approved.
- Short-lived installation tokens stored outside the image and rotated before expiry.

If an App broker is unavailable for the first deployment, use a fine-grained repository token with the same repository-only contents scope. Inject it as `GITACL_UPSTREAM_TOKEN` and keep `x-access-token` as the user.

The upstream `main` branch must have the D30 ruleset before exposure. At minimum it forbids branch deletion and non-fast-forward updates, keeps linear history and limits bypass to the explicitly approved gateway or release actor. If status checks or pull requests are enabled, test the gateway write path and bypass actor before go-live. Direct administrator writes are an audited emergency procedure.

A valid App token does not grant a user access through GitFacet. The gateway still resolves the caller through OIDC and `.org/users.yaml` on every request.

## 5. Deployment pipeline design

```text
source main
  │ CI: tests, image scan, SBOM, public-export checks
  ▼
publish immutable image digest
  │ record digest and provenance
  ▼
staging deployment
  │ wait for /ready, run OIDC and Git smoke tests
  ▼
human promotion approval
  │ deploy the exact same digest
  ▼
production deployment
  │ retain previous digest for immediate rollback
  ▼
post-deploy smoke and observation
```

Pipeline invariants:

1. Build once and promote by digest. Never rebuild from a tag between staging and production.
2. Keep staging and production image references, secrets, domains and cache volumes separate.
3. Wait for `/ready`. A failed readiness check leaves the old production revision serving.
4. Roll back by setting the previous digest. No source change or image rebuild is needed.
5. Keep tokens out of logs.
6. Run smoke tests against the public custom domain after TLS is valid.

## 6. Cloud Run and Railway comparison

| Dimension | Cloud Run on GCP | Railway |
|---|---|---|
| First request | Scale-to-zero adds cold start, image pull and josh cache rebuild. Set min instances to 1 for predictable latency. | Always-on service is warm. A restart rebuilds josh without a volume. |
| Josh cache | Writable `/tmp` is ephemeral and memory-backed. Each instance starts empty. | A volume can persist `/cache/josh` between deployments once #68 switches the generic image from `/tmp/josh-data` to `JoshPool` (this volume pattern is already used by the SaaS image). |
| Starting sizing | Begin at 1 vCPU and 2 GiB RAM for a small repository. Use 2 vCPU and 4 GiB for larger packs or concurrent pushes. Keep max instances at 1 initially. | Begin at 1 vCPU, 2 GiB RAM and a 10 GiB persistent cache volume. Increase after observation. |
| TLS and domain | Google-managed certificate through domain mapping or HTTPS load balancer. DNS and certificate readiness are separate checks. | Railway custom domain and certificates fit the existing OpenTofu path. |
| Secrets | Secret Manager and workload identity are natural GCP choices. | Railway variables and secrets fit the existing image and CD path. |
| Promotion and rollback | Deploy the immutable digest to staging, then the same digest to production. Keep the previous healthy revision. | OpenTofu models image digests and waits for deployment. Reapply the previous digest for rollback. |
| Health | Use `/ready` for readiness and `/healthz` for liveness. | Current Railway template uses `/ready` for rollout health. |
| Operational fit | Best when GCP-native IAM, autoscaling and scale-to-zero economics outweigh cache persistence. | Best first fit because Railway, OpenTofu, persistent cache and digest rollback already exist. |

### 6.1 Cache and resource sizing procedure

- Railway: start with a 10 GiB volume at `/cache/josh` and 2 GiB RAM. Alert at 60 percent, compact before 80 percent and stop new work at the critical threshold.
- Cloud Run: start with 2 GiB RAM and keep josh cache under 512 MiB until measured. The writable filesystem consumes instance memory and disappears with the instance. Use min instances 1 and max instances 1 while measuring.
- Record cache size, first `/ready` time, first clone latency, warm clone latency, fetch latency and push latency. A cache that causes memory pressure is not a valid optimization.

## 7. Health, TLS and promotion checks

`/healthz` is public liveness. It returns 200 when the process answers and does not prove that josh, the issuer or the rules are usable.

`/ready` is the rollout gate. It returns 200 only after hardened josh, a ready identity provider and a valid rules tip. A cold or failed issuer, josh or rules read returns 503. Neither endpoint requires authentication and both are no-store responses.

For each environment, provision the custom domain and certificate, verify DNS and hostname, check both endpoints, deploy staging, run smoke tests, promote the exact digest, retain the previous digest and record the rollback command.

## 8. Post-deploy E2E smoke runbook

Set:

```sh
export PUBLIC_URL=https://git.example.com
export REPO=gitfacet/company-repo
export CLONE_DIR="$(mktemp -d)"
```

### 8.1 Discovery and human CLI login

```sh
curl --fail --silent --show-error "$PUBLIC_URL/.well-known/oauth-protected-resource" | jq .
gfct auth login --url "$PUBLIC_URL"
```

Confirm Google is the issuer, the CLI ID matches `OIDC_CLI_CLIENT_ID`, and the callback is loopback.

### 8.2 Agent identity token

Run from the workload identity declared in `.org/users.yaml`:

```sh
AGENT_TOKEN="$(gcloud auth print-identity-token \
  --audiences="$PUBLIC_URL" \
  --include-email)"
test -n "$AGENT_TOKEN"
curl --fail --silent --show-error -o /dev/null -w '%{http_code}\n' \
  -u "gitfacet:$AGENT_TOKEN" \
  "$PUBLIC_URL/${REPO}.git/info/refs?service=git-upload-pack"
```

Verify issuer, single audience, subject, verified service-account email and directory binding. Never print the token in CI logs.

### 8.3 Clone, fetch and push

```sh
git clone "$PUBLIC_URL/${REPO}.git" "$CLONE_DIR/repo"
git -C "$CLONE_DIR/repo" fetch origin main
printf 'smoke %s\n' "$(date -u +%FT%TZ)" > "$CLONE_DIR/repo/smoke.txt"
git -C "$CLONE_DIR/repo" add smoke.txt
git -C "$CLONE_DIR/repo" -c user.name='GitFacet smoke' -c user.email='smoke@example.com' \
  commit -m 'smoke: gateway push'
git -C "$CLONE_DIR/repo" push origin HEAD:main
```

Use a disposable path or reviewed test file. Confirm the direct GitHub repository contains the replayed commit. Repeat clone and fetch after human CLI login. Run an agent push only if the service account is approved as a writer.

### 8.4 401 and 503 checks

Anonymous Git must return 401:

```sh
curl -sS -o /dev/null -w '%{http_code}\n' \
  "$PUBLIC_URL/${REPO}.git/info/refs?service=git-upload-pack"
```

Malformed, expired or wrong-audience tokens must also return 401 with the Basic challenge. The gateway must not look up the repository before this decision.

In a controlled staging window, make the configured issuer or josh unavailable and restore it:

```sh
curl -sS -D - -o /dev/null "$PUBLIC_URL/ready"
curl -sS -D - -o /dev/null -u "gitfacet:$AGENT_TOKEN" \
  "$PUBLIC_URL/${REPO}.git/info/refs?service=git-upload-pack"
```

During an issuer or josh-lease outage, `/ready` and an authorized Git request return 503 without `WWW-Authenticate`; when the `josh-proxy` backend itself is unreachable (including behind `StaticJosh` or an active lease), `/ready` returns 503 while proxied Git requests return 502 without `WWW-Authenticate`. Neither 503 nor 502 causes the CLI credential helper to `erase` saved credentials. After restoration, wait for `/ready` 200 and repeat fetch.

### 8.5 josh-proxy isolation

Verify externally that only the gateway TLS port is reachable. The josh listener must bind to loopback or an equivalent private interface and have no public domain.

- An external request to the josh port fails or is unroutable.
- Logs show the hardened josh capability check.
- The command line includes `--require-auth` and all three `uploadpack.allow*SHA1InWant=false` settings.
- A hidden object SHA cannot be fetched through the public gateway or an exposed josh port.

For Railway, verify that other services cannot reach pool ports without josh authentication. This is the accepted O4 observation until a separate network boundary is chosen.

### 8.6 Cold and warm latency

Measure the first request after restart or scale-to-zero, then ten warm requests:

```sh
measure() {
  label="$1"; shift
  start="$(python3 -c 'import time; print(time.monotonic())')"
  "$@" >/dev/null
  end="$(python3 -c 'import time; print(time.monotonic())')"
  python3 - "$label" "$start" "$end" <<'PY'
import sys
print(f"{sys.argv[1]} {float(sys.argv[3])-float(sys.argv[2]):.3f}s")
PY
}
measure ready-cold curl --silent --show-error --fail "$PUBLIC_URL/ready"
measure clone-cold git ls-remote "$PUBLIC_URL/${REPO}.git"
for i in $(seq 1 10); do
  measure "warm-$i" git ls-remote "$PUBLIC_URL/${REPO}.git"
done
```

Record revision, image digest, cache size, region, CPU, RAM, cold duration and warm p50/p95. Use the result to decide whether min instances, a larger Railway volume or more RAM is justified.

## 9. Decision requested from Antoine

Please confirm:

1. Railway as the first target, with Cloud Run retained as an alternative.
2. The generic image repository and exact digest.
3. Initial resources: Railway 1 vCPU, 2 GiB RAM and 10 GiB persistent josh volume, or a measured alternative.
4. GitHub App versus fine-grained token for upstream writes and the D30 bypass actor.
5. The Google service-account implementation gate in section 3.4.
6. The staging smoke-test window and owner for recording V1, V2 and V5.

After this confirmation and after #68 plus the service-account gate are complete, implementation work may add target-specific `infra/**` and `.github/workflows/**` files.
