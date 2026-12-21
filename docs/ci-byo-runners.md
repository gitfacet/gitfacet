# Run GitFacet CI in your GitHub organization

A workspace uses a customer-owned GitHub organization for private runner repositories.
GitHub hosts the ephemeral `ubuntu-latest` machines and charges that organization for Actions usage
beyond its allowance. GitFacet orchestrates the job and serves the filtered checkout. It does
not pool or resell hosted minutes from a GitFacet organization. This model keeps the customer
in control of billing, access, retention and Actions policies. Review the
[GitHub Actions terms](https://docs.github.com/en/site-policy/github-terms/github-terms-for-additional-products-and-features#actions)
and your agreement before enabling a workload. Ownership alone does not guarantee compliance.

## Configure the server

1. Register a separate GitHub App for CI. Grant repository **Administration**, **Actions**,
   **Contents**, **Secrets**, **Variables** and **Workflows** read/write and **Metadata** read.
   Keep the storage App separate. Set `GITHUB_CI_MODE=github`, `GITHUB_CI_APP_ID` and
   `GITHUB_CI_APP_PRIVATE_KEY` in the web service’s secret manager. Set `GITHUB_CI_APP_SLUG`
   to display the installation link. Configure the normal public application and gateway URLs.
2. Keep `GITHUB_CI_ORG` and `GITHUB_CI_INSTALLATION_ID` unset for multi-tenant deployments.
   A single-tenant operator may explicitly set both as a fallback. Workspace settings take
   precedence as a pair. With neither pair, CI requests return `ci_runner_not_configured`.
3. The OIDC audience defaults to `gitfacet-ci`. Set `GITHUB_CI_OIDC_AUDIENCE` to override it.
   The legacy `GITFACET_CI_OIDC_AUDIENCE` applies only when the preferred variable is absent.
   Route all Git requests for a CI token to the same gateway process during its 15-minute
   lifetime. Replay protection uses process-local state.

## Connect a workspace

1. Create a dedicated organization you control with `main` as its default branch. Enable Actions
   and GitHub-hosted Linux runners for private repositories. Limit access to trusted administrators.
   They can modify workflows and see logs. Avoid organization-wide secrets in this organization.
2. In **Workspace Settings → CI runners**, install the CI App for **All repositories** in that
   dedicated organization so it can create and access new repositories. Open GitHub’s installed
   App configuration and copy the numeric ID at the end of `/settings/installations/<id>`.
3. As a GitFacet workspace admin, enter the organization login and installation ID, then select
   **Save runner**. The server verifies the active installation against GitHub with the CI App.
   Confirm the saved organization and ID. **Clear runner** disables new jobs unless an explicit
   server fallback exists. Changing organizations does not migrate or delete existing secrets.
   Revoke old installations and remove old runner repositories when no longer needed.
4. Configure a service identity and grant it read access only to the workflow inputs. A secret
   folder must be closed, non-root, have a human admin and exclude `@all`. Deposit test values
   with `gfct secret set --dir app/prod --value-stdin NAME`. Only names are committed to
   `app/prod/.permissions`. Use `push:main` alone for production deployment credentials.

Each generated private repository contains just `.github/workflows/gitfacet-run.yml`.
GitHub Free supports repository secrets without paid Environments. Declared names appear in
workflow history. The claim step intersects explicit bindings with fresh `main` declarations,
masks each nonempty line and exports values with randomized delimiters. A declaration removal
blocks export immediately. Reconciliation removes orphaned values after seven days.

## Live smoke test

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
