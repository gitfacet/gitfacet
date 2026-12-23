# ci-runner-protocol — specification delta

## Purpose

Define how a CI job selects a runner, how an external runner obtains and executes jobs, how its
secrets are kept, and the identity a job presents to other services.

## ADDED Requirements

### Requirement: Optional workflow v2 fields

A job MAY set `runs_on`, `image` and `env`. A job without them SHALL keep its v1 digest. Rust and
TypeScript SHALL accept the same files and compute the same digests.

#### Scenario: an existing workflow

- **WHEN** a job sets none of the three fields
- **THEN** its digest is unchanged and it runs on `managed:small`

#### Scenario: a reserved environment name

- **WHEN** a job sets `env` to `PATH`, `GITFACET_ID_TOKEN` or `LD_PRELOAD`
- **THEN** the workflow is refused

#### Scenario: a name used by both env and a secret

- **WHEN** `env` contains a name declared in the secrets folder of the job
- **THEN** the push is accepted, and the run is skipped with `env_shadows_secret`, or refused if the secret was declared after dispatch

### Requirement: Labels select the runner

A job SHALL run only on a runner that has every label of `runs_on`. The labels of a pool are set by a
workspace admin and MUST be compared again when the job is leased and when it is claimed. Labels
reported by a runner SHALL only narrow the jobs it receives; a runner that reports none takes every
job of its pool. A job that no runner fits MUST be recorded as skipped and MUST NOT run elsewhere.

#### Scenario: no matching pool

- **WHEN** a job asks for `gpu` and no active pool of the workspace has this label
- **THEN** the run is skipped with `ci_runner_not_configured`, and the other jobs of the push start

#### Scenario: managed runners are off

- **WHEN** a push has a `managed:small` job and a `gpu` job, a pool has `gpu`, and no managed runner is configured
- **THEN** the managed job is skipped with `ci_runner_not_configured` and the `gpu` job is queued

#### Scenario: a label is removed while a job waits

- **WHEN** an admin removes `gpu` from the pool while a `gpu` job is queued or leased
- **THEN** the job is no longer leased and its claim is refused

#### Scenario: an image on a managed runner

- **WHEN** a job sets `image` with `managed:large`
- **THEN** the run is skipped with `image_requires_pool`

### Requirement: Runner registration

A registration token SHALL be created by a workspace admin, shown once, stored only as a hash, and
accepted once before it expires.

#### Scenario: a reused token

- **WHEN** a second machine registers with a token that was already used
- **THEN** it is refused

### Requirement: Signed runner requests

Poll and claim SHALL carry an Ed25519 signature of the method, path, timestamp, nonce and body hash.
GitFacet MUST refuse an unknown or revoked runner, a timestamp more than 60 seconds away, and a
nonce already used.

#### Scenario: a replayed request

- **WHEN** a valid request is sent twice
- **THEN** the second one is refused

#### Scenario: a forged request

- **WHEN** a request carries a runner's id with a signature from another key
- **THEN** it is refused and the nonce stays usable by the real runner

### Requirement: Exclusive leases and tenant isolation

A queued job SHALL be leased to one runner at a time, of the pool it was routed to. A runner MUST NOT
poll, claim or receive the secrets of a job of another pool or workspace.

#### Scenario: two runners poll together

- **WHEN** one job waits and two runners of its pool poll
- **THEN** one receives a lease and the other receives `204`

#### Scenario: an expired lease

- **WHEN** a runner claims after its lease expired
- **THEN** the claim is refused and the job is offered again

#### Scenario: a runner of another workspace

- **WHEN** a pool of another workspace has the same labels
- **THEN** its runners receive `204`

### Requirement: Claims repeat the authorization

A claim SHALL reread `main` and refuse a job whose workflow, secrets declaration, agent rights or
branch pushers no longer satisfy the dispatch rules.

#### Scenario: a pusher without access

- **WHEN** someone who cannot read the secrets folder pushed to the branch
- **THEN** the claim is refused and the run is closed

### Requirement: One job per ephemeral runner

An ephemeral runner SHALL receive at most one job, and SHALL be revoked when it completes, times
out, or when any claim the runner makes is refused. Revoking it MUST NOT affect another runner's lease.

#### Scenario: a second poll

- **WHEN** an ephemeral runner polls after starting a job
- **THEN** it receives `204`, and `401` once the job has completed

#### Scenario: a runner that never reports

- **WHEN** the job of an ephemeral runner times out without a callback
- **THEN** the run is closed as `timed_out` and the runner is revoked

### Requirement: Pool secrets are ciphertext only

GitFacet SHALL store the secrets of a pool only as sealed boxes for the pool's public key. It MUST
offer jobs with secrets only to runners that hold this key, and MUST deliver only names declared on
`main`.

#### Scenario: a pool without a key

- **WHEN** a job with `secrets_from` is dispatched to a pool that has no encryption key yet
- **THEN** the run is skipped with `ci_runner_not_configured`

#### Scenario: a runner with another key

- **WHEN** a job with `secrets_from` waits and a runner registered with another key polls
- **THEN** the runner receives `204`

#### Scenario: a new pool key

- **WHEN** an admin changes the key of a pool
- **THEN** the ciphertexts made for the previous key are deleted

### Requirement: Federated job identity

Managed and pool jobs SHALL receive a signed JWT whose audience names their workspace and whose
subject names the repository, event, branch, folder and job. In production without a signing key,
GitFacet MUST NOT start a pool job, and SHALL start managed jobs without an identity.

#### Scenario: a branch named like another field

- **WHEN** a job runs on the branch `x:folder:prod`
- **THEN** the colons of the branch are escaped in the subject

#### Scenario: a missing key

- **WHEN** a pool runner claims a job in production and no signing key is set
- **THEN** the claim fails with `503` and the job stays queued

#### Scenario: a managed job without a key

- **WHEN** a Fly machine claims a job in production and no signing key is set
- **THEN** the job runs without `GITFACET_ID_TOKEN`
