# Break-glass redeployment runbook

Put known-good images of the web app and the gateway back into production from an operator's machine, when `cd-saas.yml` cannot do it. The case it exists for: this repository is hosted on GitFacet itself, a bad deployment takes `gitfacet.com` down, and the fix can no longer be pushed or deployed through GitFacet.

[`infra/scripts/break-glass-redeploy.sh`](../../infra/scripts/break-glass-redeploy.sh) needs a local clone, access to Railway, and the registry that holds the images (`ghcr.io`). It uses neither `gitfacet.com`, `git.gitfacet.com` nor GitHub Actions.

If `cd-saas.yml` works, use it: its `rollback-production` job already puts the previous images back after a failed deployment.

## Two methods

| | `--method tofu` (default) | `--method railway-api` |
|---|---|---|
| How | OpenTofu, like `rollback-production`, limited to the `web` and `gateway` services | Railway's public API: set the image, then deploy |
| Needs | OpenTofu at the version in `infra/versions.tofu.env`, and the deployment values of the environment | `RAILWAY_API_TOKEN` only |
| OpenTofu state afterwards | Right | Still records the previous images: [reconcile it](#after-the-incident) |
| Safety check | Refuses the plan if anything other than the two images would change | Refuses a service that does not already run an image of the expected repository |
| Use it when | You have the deployment values | They, or the state database, are out of reach |

`railway-api` is checked against Railway's public schema and a mock, but has not yet run against real Railway (December 2026). Run the [staging drill](#staging-drill) before relying on it.

## Before an incident

1. Keep a recent clone of this repository somewhere that does not depend on GitFacet.
2. Keep the production deployment values in the password manager. GitHub never shows a secret again once saved, so they cannot be read from the `production` environment. The names are in [`infra/README.md` §3](../../infra/README.md#3-secret-mapping), plus the four `TF_VAR_otel_*` values set by `cd-saas.yml`. At the very least, keep `RAILWAY_API_TOKEN` and `RAILWAY_WORKSPACE_ID` if it is not the default.
3. Install `jq`, `curl`, `git` and OpenTofu.
4. Run the [staging drill](#staging-drill). It also downloads the OpenTofu providers into `~/.cache/gitfacet/tofu-plugins`, so that the next run does not need the provider registry.

## During an incident

### 1. Stop automatic deployments

If GitHub answers, prevent `cd-saas` from deploying over the repair, and wait for a run in progress to end:

```bash
gh variable set SAAS_CD_ENABLED --repo gitfacet/gitfacet --body false
gh run list --repo gitfacet/gitfacet --workflow cd-saas.yml --limit 5
```

### 2. Choose the images

Only exact digests (`@sha256:…`) are accepted, never a tag alone. Take the last pair that worked, from any of these:

- the log of the last good `cd-saas` run;
- the deployment history of each service in the Railway dashboard (project `gitfacet-saas-prod`);
- the registry, from the commit that was deployed: `docker buildx imagetools inspect ghcr.io/gitfacet/gitfacet-gateway-saas:<commit>` and `…/gitfacet-web:<commit>-staging` print the digest (production runs the same web image as staging).

Give only the service that is broken, or both. **Database migrations are not undone.** An older web image ignores the migrations it does not know and starts on the newer schema, so check that the older code works with it. If it does not, see [PostgreSQL backup and restore](postgres-backup-restore.md).

### 3. Dry run (the default)

Load the values without writing them in the shell history, for example from a mode-0600 file: `set -a; source <file>; set +a`. For `--method tofu`, check out the commit that is deployed: another commit can carry other settings, and the plan is then refused.

```bash
WEB=ghcr.io/gitfacet/gitfacet-web@sha256:…
GATEWAY=ghcr.io/gitfacet/gitfacet-gateway-saas@sha256:…

# Arguments, tools and variables only; contacts nothing:
infra/scripts/break-glass-redeploy.sh --web-image "$WEB" --gateway-image "$GATEWAY" --offline
# Reads the state and Railway, prints the old and new images, changes nothing:
infra/scripts/break-glass-redeploy.sh --web-image "$WEB" --gateway-image "$GATEWAY"
```

Note the current images it prints: they are the way back. With `--method tofu` they come from the OpenTofu state (while `--method railway-api` reads Railway directly), so after an unreconciled `--method railway-api` rollback, check Railway before treating them as the live images.

A refused plan names what else would change, never a value. `secret variables -NAME` or `variables (NAME)` means that `NAME` is missing or different on this machine; `deploy (registry_credentials)` means another registry token than the deployed one. Fix the value, or use `--method railway-api`, which leaves every setting but the image alone.

### 4. Redeploy

```bash
infra/scripts/break-glass-redeploy.sh --web-image "$WEB" --gateway-image "$GATEWAY" \
  --execute --confirm gitfacet-saas-prod
```

`web` goes first, then `gateway`. If a deployment fails, Railway keeps serving the previous version and the script stops there.

| Exit code | Meaning |
|---:|---|
| 0 | Redeployed and answering (or dry run accepted) |
| 1 | Refused, or failed: read the message |
| 3 | Redeployed on Railway, but the smoke check of `git.gitfacet.com` fails: look at DNS, TLS and the service logs |
| 64 | Wrong arguments, nothing was contacted |

Then open `https://gitfacet.com/api/health`: the smoke check covers the gateway only.

## After the incident

1. **Only after `--method railway-api`:** run the same images with `--method tofu --execute` as soon as the deployment values are available. Because the state still holds the old digests, OpenTofu records the new digests and starts a rolling deployment of those same images. Until then, the next failed `cd-saas` deployment would "roll back" to the bad images.
2. Revert the bad commit on `main` first: the next `cd-saas` run deploys the head of `main`.
3. Re-enable deployments: `gh variable set SAAS_CD_ENABLED --repo gitfacet/gitfacet --body true`.
4. Record the start and end times, the images before and after, and the method used.

## Staging drill

Run it once per method, then after any change to the script, `infra/modules/railway` or the Railway provider. Load the **staging** values, and use an image pair that staging ran recently:

```bash
infra/scripts/break-glass-redeploy.sh --env staging --method tofu \
  --web-image "$WEB" --gateway-image "$GATEWAY" --execute --confirm gitfacet-saas
infra/scripts/break-glass-redeploy.sh --env staging --method railway-api \
  --web-image "$WEB" --gateway-image "$GATEWAY" --execute --confirm gitfacet-saas
```

Finish with a `cd-saas` run to bring staging back to `main`. Without any account, step 17c of `infra/tests/dry-run.sh` runs both methods against mock services.
