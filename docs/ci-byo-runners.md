# CI runners

A job chooses its runner with `runs_on` in `.gitfacet/ci.yaml`:

| `runs_on` | Runner |
|---|---|
| `managed:small` (default), `managed:medium`, `managed:large` | A new Fly machine per job with 2, 4 or 8 CPUs and 2, 8 or 16 GB of memory. If the workspace connected a GitHub organization, the job runs there instead |
| Your own labels | An [external runner pool](#external-runner-pools) on your machines |

Without a matching runner the job is skipped with `ci_runner_not_configured`, and the others start.
[ADR-030](adr/ADR-030-unified-runner-protocol.md) explains the design.

```yaml
version: 1
jobs:
  train:
    on: [push:main]
    as: agent-ci
    runs_on: [gpu, linux]        # one label or a list: the pool must have them all
    image: ghcr.io/acme/train:3  # external pools only, on a runner that has Docker
    env:
      MODE: full                 # plain text, visible to readers of this file
    run: [./train.sh]
```

## External runner pools

The server needs `CI_JOB_OIDC_PRIVATE_KEY` (see [Job identity](#job-identity)).

1. As a workspace admin, open **Workspace Settings → CI runners → External pools** and create a pool
   with its labels.
2. Run the displayed `gfct-runner register` command on the machine within 60 minutes, then
   `gfct-runner run`. The token works for one machine. **Add runner** gives another one.
3. Use **Add one-job runner** for machines that are discarded after a job. GitFacet revokes such a
   runner when its job completes, times out or is refused.

[`gfct runner`](../cli/README.md#gfct-runner-self-hosted-runner-pools) does the same from a terminal.

Removing a label from a pool also withholds the jobs already waiting for it. A runner registered with
`--labels` only receives jobs whose labels it has all been given. Without the option, it takes every
job of its pool.

Anyone who administers a machine of the pool can read the code and secrets of its jobs.

**Secrets.** Deposit them as usual, after a job on `main` reads the folder. They are encrypted on
your computer for the pool's key, and GitFacet cannot open them. The first runner that is not limited
to one job gives the pool its key. Until then, jobs with `secrets_from` are skipped. A runner with another key is marked **no secrets** and only
receives jobs without `secrets_from`. **Use for secrets** switches the pool to that runner's key and
deletes the stored secrets: deposit them again. Jobs on different runners need separate secrets folders.

## Job identity

Jobs on managed runners and external pools receive `GITFACET_ID_TOKEN`, a signed token that a cloud
provider can exchange for short-lived credentials. Configure the provider with:

- issuer: `https://<your GitFacet host>/api/oidc/ci`
- audience: `urn:gitfacet:workspace:<workspace id>`
- subject: `workspace:<id>:repo:<id>:event:push%3Amain:ref:main:folder:<folder>:job:<name>`

Always test the subject, or at least the repository, event and branch. The audience alone accepts
every job of the workspace.

Without a signing key in production, managed jobs run without this variable and external pools do not
start jobs. Create the key once per environment, without writing it to disk:

```bash
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 |
  gh secret set CI_JOB_OIDC_PRIVATE_KEY --env staging
```

## GitHub Actions in your organization

GitFacet creates private runner repositories in the connected organization.
GitHub hosts the ephemeral `ubuntu-latest` machines and charges that organization for Actions usage
beyond its allowance. GitFacet orchestrates the job and serves the filtered checkout. It does
not pool or resell hosted minutes from a GitFacet organization. This model keeps the customer
in control of billing, access, retention and Actions policies. Review the
[GitHub Actions terms](https://docs.github.com/en/site-policy/github-terms/github-terms-for-additional-products-and-features#actions)
and your agreement before enabling a workload. Ownership alone does not guarantee compliance.

### Configure the server

Apply migrations through `0018_ci_runner_pools`. Each CI installation can belong to one
workspace. Resolve any duplicate assignments before `0014_ci_runner_installation_owner`.

Create a dedicated public GitHub App for each environment so customers can install it on
their organizations. Keep it separate from the source and storage Apps. Run the matching
command, open the printed local URL and click **Create GitHub App**.

```bash
infra/github-app/create-app.sh staging --ci
infra/github-app/create-app.sh production --ci
```

The helper writes four environment secrets and the App slug variable. Rerun `cd-saas` to
enable connections. See [GitHub CI App](../infra/README.md#github-ci-app) for rotation
and how to disable CI.

The [manifest](../infra/github-app/ci-manifest.json) grants repository **Administration**,
**Actions**, **Contents**, **Secrets**, **Variables** (`actions_variables`) and **Workflows**
read/write, **Metadata** read, and organization **Members** read. It requests user
authorization (OAuth) during installation. The callback is
`https://gitfacet.com/api/github/ci/callback` in production and
`https://staging.gitfacet.com/api/github/ci/callback` in staging. Webhooks are inactive.

For a self-hosted web service, configure the public application and gateway URLs,
`GITHUB_STATE_SECRET` (at least 32 bytes), `GITHUB_CI_MODE=github`, `GITHUB_CI_APP_SLUG`
and the CI App's `GITHUB_CI_APP_ID`, `GITHUB_CI_APP_PRIVATE_KEY`, `GITHUB_CI_APP_CLIENT_ID`
and `GITHUB_CI_APP_CLIENT_SECRET`. Use the callback path above on your own host.
Legacy server-wide `GITHUB_CI_ORG` and `GITHUB_CI_INSTALLATION_ID` are ignored.

The OIDC audience defaults to `gitfacet-ci`. Set `GITHUB_CI_OIDC_AUDIENCE` to override it.
The legacy `GITFACET_CI_OIDC_AUDIENCE` applies when the preferred variable is absent or
blank. Route all Git requests for a CI token to the same gateway process during its
15-minute lifetime. Replay protection uses process-local state.

### Connect a workspace

1. Create a dedicated organization you control with `main` as its default branch. Enable Actions
   and GitHub-hosted Linux runners for private repositories. Limit access to trusted administrators.
   They can modify workflows and see logs. Avoid organization-wide secrets in this organization.
2. As a workspace admin, open **Settings → CI runners**. For a dedicated organization,
   select **Connect GitHub runner organization**. Sign in as a GitHub organization owner and
   install the CI App for **All repositories** so it can access new runner repositories.
   Complete authorization in the same browser and workspace within ten minutes. GitFacet checks
   the signed state, cookie, user installation list, active owner role and current CI App account
   before saving. It revokes the temporary OAuth token and leaves source integrations unchanged.

   **Manual entry** is available only for an organization that already has an active, verified
   GitHub organization installation in this workspace. Install the CI App on that organization,
   then enter its login and the CI App’s numeric installation ID from the end of
   `/settings/installations/<id>`. Select **Save runner**. GitFacet checks local ownership before calling
   GitHub and verifies the stable account ID as well as the login.
3. Confirm the saved organization and installation ID. **Clear runner** stops new jobs.
   Changing or clearing an organization leaves existing secrets in the previous one.
   Deposit them again in the new organization. Revoke old installations and remove old
   runner repositories when no longer needed.
4. Configure a service identity and grant it read access only to the workflow inputs. A secret
   folder must be closed, non-root, have a human admin and exclude `@all`. Deposit test values
   with `gfct secret set --dir app/prod --value-stdin NAME`. Only names are committed to
   `app/prod/.permissions`. Use `push:main` alone for production deployment credentials.

BYO clients encrypt values locally with NaCl sealed boxes. Each generated private repository contains just `.github/workflows/gitfacet-run.yml`.
GitHub Free supports repository secrets without paid Environments. Declared names appear in
workflow history. The claim step intersects explicit bindings with fresh `main` declarations,
masks each nonempty line and exports values with randomized delimiters. A declaration removal
blocks export immediately. Reconciliation removes orphaned values after seven days.

### Live smoke test

Use an isolated workspace with disposable values, a closed `app/prod` folder, a service
`agent-ci` and a test admin who can read all of its inputs. Start with this file on `main`
at `.gitfacet/ci.yaml` and use the GitFacet gateway for all pushes.

```yaml
version: 1
jobs:
  verify:
    on: [push:main, pull_request]
    as: agent-ci
    secrets_from: app/prod
    run:
      - "false"
      - echo DEPLOY
```

1. **Failing step.** Push the workflow. The Actions execution step must fail, the GitFacet
   conclusion must be `failure`, and the command output must contain no `DEPLOY` line.
2. **Multiline secret.** Run `printf 'first\nsecond' | gfct secret set --dir app/prod --value-stdin SMOKE_KEY`.
   Replace `run` with the following commands and push. The job must succeed without printing
   either value. With an unrelated disposable repository secret named `UNDECLARED`, verify
   the workflow contains no binding for it.

   ```yaml
   run:
     - '[[ "$SMOKE_KEY" == $''first\nsecond'' ]]'
     - '[[ ! -v UNDECLARED ]]'
     - sleep 30
   ```

3. **Visible PR check.** Push a topic branch that changes a visible source file and open a
   GitFacet PR. Use `gfct pr view <number>` and `gfct pr checks <number>` during dispatch,
   execution and completion. Expect `queued`, `running` and `completed / success` for `verify`.
   Repeat with a reader who sees the diff but lacks access to `app/prod`. Both views must
   omit the check. Advance the PR and confirm the old completion stays on the old revision.
4. **Bootstrapper upgrade.** In a disposable existing v1 runner, confirm the workflow is
   the only file. Trigger a job and verify a single in-place update with
   `# gitfacet-ci-bootstrapper: v2`. Trigger again with identical declarations and confirm the
   workflow SHA is unchanged. Run `gfct secret rm --dir app/prod SMOKE_KEY` and confirm its
   binding disappears. Remove the test workflow and any disposable runner secrets.

## Automatic cleanup

The production web service cleans up on its own. Operators have nothing to schedule. Thirty seconds
after it starts, then one hour after each pass ends, it:

1. deletes expired log rows, at most 10,000 per pass;
2. closes the jobs that no runner claimed in time or that never reported their result, and revokes the
   one-job runner of a job that never reported. A push to the repository does the same at once;
3. sweeps the secrets of each enabled repository that has a provisioned runner or secrets in an
   external pool, at most once per 24 hours across all replicas and restarts.

When a sweep finds a secret that `main` no longer declares:

- on Fly or GitHub, it is deleted at least seven days after a sweep first saw it undeclared;
- in an external pool, it is deleted at once, except during the hour that follows its deposit.

A repository is skipped when GitFacet has no access to it or when one of its `.permissions` files is
malformed. If GitHub fails while its permissions load, it counts as failed. In all these cases no
secret is listed or deleted, and the next attempt comes after 24 hours. Without managed runners or a
connected organization, only the secrets of external pools are swept.

Each pass writes one `ci_maintenance.completed` line with counts only (`purged`, `expired`, `swept`,
`skipped`, `failed`, `deleted`). `ci_maintenance.unavailable` means the pass stopped early.

A signed `POST /api/internal/ci/reconcile` still sweeps one repository on demand.

## Optional Fly Machines backend

Managed Fly Machines stays off without `FLY_*` settings. To enable it on a separate deployment,
publish the [runner image](#runner-image) to a registry accessible by Fly and set `FLY_CI_RUNNER_IMAGE` to its digest
(`ghcr.io/gitfacet/ci-runner@sha256:…`) or a registry-enforced immutable version tag. Set
`FLY_API_TOKEN` and `FLY_CI_ORG` for a dedicated Fly organization. Keep the CI network isolated
from production services. These three settings enable `FLY_CI_MODE=fly` automatically.
`disabled` turns managed runners off. `mock` is non-production only and simulates provisioning
and dispatch without executing jobs. The API defaults to `https://api.machines.dev/v1`.
`FLY_CI_REGION` is optional. `FLY_CI_OIDC_AUDIENCE` falls back through `GITHUB_CI_OIDC_AUDIENCE`,
`GITFACET_CI_OIDC_AUDIENCE` and `gitfacet-ci`. Configure the public application and gateway URLs.
Route each job's Git requests to the same gateway process for single-use enforcement.

Fly deposits pass through GitFacet memory over TLS to Fly Vault. Disable body capture on
proxies, tracing and logs. A separate Fly App holds each folder's secrets. Only names declared
on `main` are bound at launch. Fly rejects `FLY_*`, `CI`, and shell, loader and transport
control variables such as `BASH_ENV`, `PATH` or `GIT_CONFIG`. Both providers reserve
`GITFACET_*` and `GITHUB_*`. An ephemeral machine claims with Fly OIDC. The runner masks
literal secret lines in output before uploading at most 1 MiB. GitFacet expires logs after
seven days. Expired logs are unreadable even between sweeps.

For both providers, `gfct secret set --value-stdin` removes one final LF or CRLF and preserves
interior line breaks. To retain a final newline in a key file, append one extra newline when
piping it into the CLI.

### Runner image

[`ci-runner/`](../ci-runner/Dockerfile) is Ubuntu 24.04 LTS (`linux/amd64`) with Node.js 24 and npm,
Python 3 with pip and venv, GCC, Make, Git, OpenSSH, curl, jq and the usual archive tools. Jobs run as
`runner` (UID 10001) and can install more: `pip install` and `npm install -g` work directly, and
`sudo` needs no password. Run `sudo apt-get update` before `sudo apt-get install`, because the image
ships no package lists. To use pnpm or Yarn, run `sudo corepack enable`. The prefix that lets
`npm install -g` work without `sudo` is set in `~/.npmrc`: append to that file instead of replacing it.
Nothing installed by a job reaches the next one.

A job ends when its shell exits. Background processes that still hold its output, such as `npm start &`,
then have 2 seconds to finish. What they write later is dropped, and they are killed.

The security boundary is the same as for GitHub's `ubuntu-latest`: the single-use Firecracker microVM,
and one Fly App per secrets folder. User `runner` inside the machine is not a boundary, so a job can
become root there and read everything the machine holds, including its declared secrets.

`image:` and Docker builds are not available on managed runners. Use an
[external runner pool](#external-runner-pools) for a custom image.

The [`publish-ci-runner`](../.github/workflows/publish-ci-runner.yml) workflow builds the image, runs
a job inside it, scans it, then pushes it to `ghcr.io/gitfacet/ci-runner`. It starts when `ci-runner/`
changes on `main`. Start it by hand to pick up Ubuntu security updates. It deploys nothing: copy
`FLY_CI_RUNNER_IMAGE` from the run summary. A new GHCR package is private, so check that Fly can pull it.

### Local verification

From `web/`, run `node --test lib/ci-fly-e2e.test.ts`. On Linux, run the same suite inside the
built image with `GITFACET_TEST_RUNNER_IMAGE="$(docker build -q ../ci-runner)" node --test lib/ci-fly-e2e.test.ts`.
The test uses disposable keys, a local Fly API and Unix-socket issuer, Git HTTP and PGlite.
It requires Bash, curl, jq, Git, coreutils, ssh-keygen and Python 3 for the host run.
