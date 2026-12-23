# ADR-030 — Unified runner protocol, workflow v2 and federated job identity

## Status

**Proposed, December 22, 2026.** Extends [ADR-026](ADR-026-ci-secrets-and-isolated-runners.md), which
stays in force for managed Fly Machines, GitHub BYO runners and the authorization of a dispatch.

## Context

ADR-026 offers two runners: a Fly machine of one size, and GitHub Actions in a customer's
organization. Customers also need their own machines (GPU, arm64, a private network), larger managed
machines, their own container image, plain environment variables, and a way to reach a cloud account
without storing a long-lived key. Each of these must keep the guarantees of ADR-026: rights are read
from a fresh `main`, a job that changed after dispatch is refused, and GitFacet never shows a secret.

## Decision

### 1. Workflow v2 adds three optional job fields

| Field | Value | Default |
|---|---|---|
| `runs_on` | One label, or a list of 1 to 8 distinct labels. A runner must have all of them. `managed:small`, `managed:medium` and `managed:large` stand alone | `managed:small` |
| `image` | An OCI image reference. External pools only | The runner's own environment |
| `env` | At most 50 string values of at most 4 KiB. Names that control a shell, a loader, a proxy, Git, Fly or GitFacet are refused | None |

`version` stays `1`: a file without these fields means what it meant. Its digest keeps the exact
`gitfacet.workflow.v1` bytes, so jobs queued during a deployment stay valid. A job that sets a new
field uses `gitfacet.workflow.v2`: for each field, its name, its number of values, then each value
preceded by its byte length. Lengths make the encoding unambiguous. The Rust and TypeScript
implementations share one vector file, `server/crates/acl/testdata/workflow-v2.json`.

A name present in both `env` and the secrets of `secrets_from` is not a syntax error: both parsers
accept the file, so declaring a secret never blocks later pushes. The job is skipped at dispatch, and
refused at claim if the secret was declared in between.

### 2. A job's labels choose its runner

- `managed:*` uses the workspace's GitHub BYO organization when one is connected, otherwise Fly.
- Any other label selects the oldest active pool of the workspace that has every requested label.
  Labels reported by a runner never select a pool: a machine cannot attract jobs by claiming one.
- Labels are compared again at lease and at claim. A job waiting for a label that an admin removed is
  withheld until the label returns or the job expires. A runner that reports labels only receives
  jobs that ask for nothing else; one that reports none takes every job of its pool.
- A job with `secrets_from` also needs the selected pool to have an encryption key. Without one it is
  skipped at once, because no runner could open its secrets.
- When nothing fits, including `managed:*` with no managed runner configured, the run is recorded as `skipped` with a reason visible to its readers:
  `ci_runner_not_configured`, `image_requires_pool` or `env_shadows_secret`. Other jobs still start.

| Label | Fly machine |
|---|---|
| `managed:small` | 2 shared CPUs, 2 GiB |
| `managed:medium` | 4 dedicated CPUs, 8 GiB |
| `managed:large` | 8 dedicated CPUs, 16 GiB |

GitHub BYO ignores the size. It receives `env` as `export` lines before the commands, so existing
runner repositories need no upgrade.

### 3. Runner Protocol v1

All routes are `POST` with JSON bodies of at most 16 KiB.

| Route | Purpose |
|---|---|
| `/api/v1/runner/register` | Exchanges a registration token for a runner identity |
| `/api/v1/runner/poll` | Returns `204`, or a job leased to this runner for 60 seconds |
| `/api/v1/runner/claim` | Turns the lease into a running job and returns what it needs |
| `/api/internal/ci/callback` | Existing route. Reports the conclusion and the scrubbed log |

- **Registration token**: created by a workspace admin, shown once, stored as SHA-256, valid for
  60 minutes and one runner. It can be limited to ephemeral runners.
- **Authentication**: each runner signs the method, path, timestamp, nonce and body hash with its own
  Ed25519 key. The window is 60 seconds either way and a nonce works once. GitFacet holds only the
  public key, so a database leak does not let anyone act as a runner.
- **Lease**: `FOR UPDATE SKIP LOCKED` gives a job to one runner. An expired lease returns the job to
  the queue. A job waits at most 60 minutes for a runner.
- **Claim**: the code path of ADR-026 with the lease in place of the machine's OIDC token. It rereads
  `main`, compares the workflow digest, checks every pusher of the branch against every folder the
  agent can read, and moves `queued` to `running` in one statement that also tests the runner, pool,
  workspace and lease. The Git token lasts 15 minutes, works once and is tied to one commit.
- **Ephemeral runner**: gets one job in its lifetime. It is revoked when that job completes,
  times out without a report, or as soon as any claim it makes is refused.
- **Isolation**: every statement is scoped by workspace and pool. Composite foreign keys make a run
  attached to another workspace's pool impossible to store.

### 4. A pool's secrets are ciphertext that GitFacet cannot open

A pool has one X25519 key. GitFacet stores its public half. The web app and the CLI encrypt a value
for it with a NaCl sealed box before sending it, and the database holds only the result.

- The first lasting runner that registers with a key gives it to the pool. An admin can also set it
  at creation or change it later. Changing it deletes the stored ciphertexts, which nobody could open.
- Only runners holding that key are offered jobs with `secrets_from`.
- A folder's secrets are deposited on the runner used by the jobs that read them. Jobs on different
  runners need separate secrets folders. `?pool=<id>` names the pool before a workflow exists.
- A ciphertext whose declaration left `main` is never delivered, and reconciliation deletes it.

### 5. Each managed or pool job receives a signed identity

`GITFACET_ID_TOKEN` is a JWT that a cloud provider accepts in exchange for short-lived credentials.

- Issuer: `<app>/api/oidc/ci`, with public discovery and key documents.
- Audience: `urn:gitfacet:workspace:<workspace id>`. A token of one workspace is useless in another.
- Subject: `workspace:<id>:repo:<id>:event:<event>:ref:<ref>:folder:<folder>:job:<name>`. Values are
  percent-escaped (`push%3Amain`), so a branch name cannot imitate another field.
- Other claims: `workspace_id`, `repo_id`, `workflow_dir`, `job_name`, `agent_identity`,
  `secrets_from`, `ref`, `head_sha`, `trigger_event`, `jti`.
- Lifetime: the job's timeout plus 5 minutes.
- Key: `CI_JOB_OIDC_PRIVATE_KEY`, P-256 (ES256) or RSA of at least 2048 bits (RS256). In production
  without a key, managed jobs start without an identity, as they did before, and a pool's claim fails
  before the job is consumed. A key that is set but unusable fails both. Elsewhere the process
  generates one.

The token is masked in logs. Neither `env` nor a secret can replace it. GitHub BYO jobs do not get
one: GitHub would print it in the log of the run step, and offers its own identity.

## Consequences

- A runner owner can read what its jobs can read, including their secrets. A pool is as trusted as
  the people who administer its machines.
- Runners that must open the same secrets have to share the pool's private key.
- A pool is disabled, never deleted, so past runs keep their history. Disabling revokes its runners,
  deletes its tokens and secrets, and cancels waiting jobs.
- Replacing the job identity key has no overlap: tokens already issued stop verifying once the
  provider refreshes the key document, which GitFacet serves as `no-store`. Replace it while no job needs it.
- OpenTofu keeps managed Fly off until its token, organization, image and the identity key are all set.
  A deployment configured by hand works without the key.

## Rejected alternatives

- **A shared secret per pool.** One stolen machine would impersonate all the others, and revoking it
  would mean reconfiguring the pool.
- **Pushing jobs to runners.** It requires an inbound port on customer machines.
- **Encrypting each secret for every runner.** A runner added later could not open existing values,
  and GitFacet could not add it without the plaintext.
- **Matching the labels a runner reports.** A compromised machine could then attract jobs meant for
  another one. Only an admin sets the labels of a pool.
- **`version: 2` for workflows.** It would force every file to change for optional fields.

## References

- [`ci-runner-protocol`](../../openspec/changes/add-unified-runner-protocol/specs/ci-runner-protocol/spec.md)
- [CI runners operator guide](../ci-byo-runners.md)
- [ADR-026 — CI secrets and isolated runners](ADR-026-ci-secrets-and-isolated-runners.md)
