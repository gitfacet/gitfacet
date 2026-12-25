# Self-hosted runners

`gfct-runner` runs GitFacet CI jobs on your own machines: a server, a Kubernetes cluster or
single-use VMs. It only makes outgoing HTTPS requests, so it needs no open port and works behind
NAT and firewalls.

This page covers [how it works](#how-it-works), [installation](#install),
[security boundaries](#security-boundaries) and the
[Runner Protocol v1](#gitfacet-runner-protocol-v1) specification for other implementations.
For jobs on GitHub Actions in your own organization, see [ci-byo-runners.md](ci-byo-runners.md).

## How it works

```text
your machine                                   GitFacet
------------                                   --------
gfct-runner register  -- public keys -------->  runner pool
gfct-runner run       -- signed poll -------->  a job is waiting?
                      -- signed claim ------->  single-use Git token, sealed secrets, commands
  git fetch           -- single-use token --->  gateway: only the files the job's identity can read
  run the commands
                      -- result, clean log -->  callback
```

1. **Register** creates two key pairs on the machine. An Ed25519 key signs requests, and an X25519
   key decrypts secrets. Only the public halves leave the machine. Runners of the same pool can
   [share the X25519 key](#one-encryption-key-per-pool).
2. **Run** polls for a job, claims it, and downloads the source as a shallow filtered clone.
3. The commands run with `bash -euo pipefail`, in the repository root, with a time limit.
4. The runner removes secrets from the output and reports the result.

Each job gets a new container or a new private directory, which is destroyed on every exit path:
success, failure, timeout, `SIGINT` and `SIGTERM`.

### Executors

| `--executor` | Isolation | Use it for |
|---|---|---|
| `docker` (default), `podman` | One new hardened container per job | Long-lived machines |
| `sandbox-shell` | None of its own: a shell with a clean environment | VMs and pods destroyed after one job |

`sandbox-shell` requires a runner registered with `--ephemeral`. The job runs as the runner's own
user, so it could otherwise read a reusable identity from disk. The runner deletes the single-use
identity before the commands start.

### What a job can use

- The repository at the claimed revision, as the current directory.
- The variables of the job, its declared secrets, and `GITFACET_ID_TOKEN`.
- `PATH`, `HOME` and, with `sandbox-shell`, `TMPDIR`. Nothing else from the host environment.

In a container, `/work` and `/tmp` are writable and the rest of the filesystem is read-only. The
job runs with the runner's user id and without Linux capabilities, so `apt-get install` does not
work: choose an `image` that already contains the tools, plus `bash`. `/tmp` is a 512 MB memory
filesystem that allows execution, because many build tools run what they write there.

With rootless Docker, the job sees itself as user 0. That is still the runner's own unprivileged user
on the machine, not root, and the job has no capabilities there either.

The clone and the image pull have 4 minutes together, separate from the job's `timeout_minutes`.

## Install

Create a registration token for your runner pool in GitFacet, or with
[`gfct runner token create`](../cli/README.md#gfct-runner-self-hosted-runner-pools). Pass it through the
`GFCT_RUNNER_TOKEN` environment variable rather than `--token`: other users of a machine can read
command lines.

The machine needs `git`, and Docker or Podman for the container executors. Rootless Docker and
rootless Podman work without extra options: start the runner directly on the machine, as the user who
owns the rootless engine. The systemd unit and the Compose file below are written for the system-wide
Docker daemon.

### From a release

The [`release-runner` workflow](../.github/workflows/release-runner.yml) publishes each version as a
`runner-vX.Y.Z` release on
[gitfacet/homebrew-tap](https://github.com/gitfacet/homebrew-tap/releases), the public repository
that also holds the CLI. If the version you want is not listed there,
[build it from source](#from-source).

Archives exist for `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` (both static) and
`aarch64-apple-darwin`. Each one contains the binary, the
[systemd unit](../deploy/runner/gfct-runner.service) and the license:

```bash
version=0.1.1
archive="gfct-runner-v$version-x86_64-unknown-linux-musl.tar.gz"
curl -fsSL --remote-name-all \
  "https://github.com/gitfacet/homebrew-tap/releases/download/runner-v$version/{$archive,SHA256SUMS}"
sha256sum --ignore-missing -c SHA256SUMS   # macOS: shasum -a 256 --ignore-missing -c SHA256SUMS
tar -xzf "$archive"
sudo install -m 0755 gfct-runner /usr/local/bin/gfct-runner
```

The same workflow publishes the container images, for `linux/amd64` only. On an ARM machine, build
them from source.

| Image | Use it for |
|---|---|
| `ghcr.io/gitfacet/gfct-runner:X.Y.Z` | Single-use pods (`sandbox-shell`) |
| `ghcr.io/gitfacet/gfct-runner:X.Y.Z-docker` | Docker executor |

A published version is never replaced, and there is no `latest` tag.

### From source

```bash
cargo install --locked --path runner                                                   # binary
docker build -f deploy/runner/Dockerfile -t gfct-runner runner                         # single-use pods
docker build -f deploy/runner/Dockerfile --target docker -t gfct-runner:docker runner  # Docker executor
```

### Try it on your machine

```bash
read -rs GFCT_RUNNER_TOKEN && export GFCT_RUNNER_TOKEN
gfct-runner register --url https://gitfacet.com --name my-laptop
unset GFCT_RUNNER_TOKEN
gfct-runner run --once
```

This runner takes any job sent to its pool. See [labels](#labels) to restrict it.

On macOS, Docker often cannot mount the default temporary directory. Add a directory under your home
with `--work-dir`.

### Labels

The labels in a job's `runs_on` choose a pool, and an administrator sets the labels of each pool in
GitFacet. Inside the pool, `--labels` can only restrict what a runner takes:

- **Without `--labels`**, the runner takes any job sent to its pool. This is the usual choice.
- **With `--labels`**, the runner takes a job only if it has **all** the labels in `runs_on`. For
  example, a runner with `--labels linux,gpu` takes `runs_on: gpu` and `runs_on: [linux, gpu]`, but not
  `runs_on: [linux, arm64]`.

A label that the pool does not have attracts no job. To change a runner's labels, register it again.

### One encryption key per pool

A pool has one encryption key. GitFacet offers a job that uses secrets only to runners that hold it.
By default each runner makes its own key, so only one runner of the pool gets those jobs. **When a
pool has several runners, or single-use runners, give all of them the same key:**

1. Create the key once, on a trusted machine. The command prints the public half. An existing file is
   never replaced.

   ```bash
   gfct-runner keygen-encryption --out pool.key
   ```

2. Give the key to the pool. The first runner registered **without** `--ephemeral` does it:

   ```bash
   read -rs GFCT_RUNNER_TOKEN && export GFCT_RUNNER_TOKEN
   gfct-runner register --url https://gitfacet.com --name pool-key \
     --encryption-key-file pool.key --config ./pool-key-runner.json
   unset GFCT_RUNNER_TOKEN
   ```

   If this runner only serves to set the key, revoke it in GitFacet and delete
   `pool-key-runner.json`, which contains a copy of the key. The pool keeps its public key. If the pool
   already had another key, first choose **Use for secrets** next to this runner in GitFacet: it
   deletes the secrets already stored for the pool, so deposit them again.
3. Register every other runner with `--encryption-key-file`, single-use ones included. Each one needs a
   registration token of its own in `GFCT_RUNNER_TOKEN`:

   ```bash
   # A second long-lived machine
   read -rs GFCT_RUNNER_TOKEN && export GFCT_RUNNER_TOKEN
   gfct-runner register --url https://gitfacet.com --name builder-2 --encryption-key-file pool.key
   unset GFCT_RUNNER_TOKEN
   rm pool.key
   gfct-runner run

   # A single-use VM
   read -rs GFCT_RUNNER_TOKEN && export GFCT_RUNNER_TOKEN
   gfct-runner register --url https://gitfacet.com --name "$(hostname)" --ephemeral \
     --encryption-key-file pool.key
   unset GFCT_RUNNER_TOKEN
   rm pool.key
   gfct-runner run --executor sandbox-shell
   ```

   Both decrypt the same secrets, and each keeps its own signing key.

The key file must be readable by its owner only (`chmod 600`). One exception: a file that belongs to
root and that a group can only read, because that is how Kubernetes mounts a Secret for a pod that
does not run as root. `register` copies the key into the runner's identity file, so delete the key
file from the machine afterwards. This is required with `sandbox-shell` outside Kubernetes: the job
runs as the same user and could read it.

Keep one copy in your secret manager. Without it, you cannot add a runner that opens the stored
secrets. **Whoever obtains the key can decrypt all the secrets of the pool**, so use separate pools for
machines you trust differently. To replace the key, create a new one, repeat the steps above, and
change the secrets themselves if the old key may have leaked.

### Docker Compose

[`deploy/runner/docker-compose.yml`](../deploy/runner/docker-compose.yml) runs a long-lived runner
that starts job containers through the Docker socket. The commands are at the top of the file.

### systemd, on Hetzner, AWS or any Linux server

[`deploy/runner/gfct-runner.service`](../deploy/runner/gfct-runner.service) is a hardened unit. The
commands are at the top of the file.

- **Hetzner Cloud:** a small server with Docker is enough. The Cloud Firewall can block all incoming
  traffic except your own SSH access.
- **AWS EC2:** launch the instance with
  `--metadata-options HttpTokens=required,HttpPutResponseHopLimit=1`. Job containers then cannot
  reach the instance's credentials. Give the instance role no permission that jobs should not have.

For single-use VMs, register with `--ephemeral`, run with
`--executor sandbox-shell`, then destroy the VM. Block the metadata address `169.254.169.254` for the
runner's user before the job starts: user data often contains the registration token, and any process
on the VM can read it from there.

### Kubernetes

[`deploy/runner/k8s-ephemeral-job.yaml`](../deploy/runner/k8s-ephemeral-job.yaml) is a single-use
pod with a read-only root filesystem, no capabilities and no service account token. An init container
registers the runner, so the registration token and the pool's key file never reach the job's
container. The runner deletes its identity, which holds a copy of the key, before the commands start.

**First, once per pool, give the pool its encryption key.** GitFacet takes it from a runner registered
without `--ephemeral`. Single-use pods cannot set it, and until it is set they receive no job that uses
secrets. On a trusted machine, with a registration token of its own:

```bash
gfct-runner keygen-encryption --out pool.key
read -rs GFCT_RUNNER_TOKEN && export GFCT_RUNNER_TOKEN
gfct-runner register --url https://gitfacet.com --name pool-key \
  --encryption-key-file pool.key --config ./pool-key-runner.json
unset GFCT_RUNNER_TOKEN
```

[One encryption key per pool](#one-encryption-key-per-pool) explains how to clean up this runner, and
what to do if the pool already has another key.

Then store the same key in a Kubernetes Secret. The template mounts it read-only with mode `0400`:

```bash
kubectl -n gitfacet-runners create secret generic gfct-runner-encryption --from-file=key=pool.key
```

A registration token works once and expires after 60 minutes, so each pod needs its own. The file
explains what this means for several pods and for KEDA. Protocol v1 does not expose the number of
waiting jobs, so an autoscaler needs a schedule or a metric of your own.

### Options

`gfct-runner register`

| Option | Meaning |
|---|---|
| `--url` | GitFacet origin. Must be HTTPS, except for `localhost` and loopback addresses |
| `--name` | How the runner appears in its pool |
| `--labels a,b` | Take only the jobs whose `runs_on` labels are all in this list. Default: any job sent to the pool. See [labels](#labels) |
| `--token` | Registration token. Prefer `GFCT_RUNNER_TOKEN` |
| `--ephemeral` | Single-use runner |
| `--encryption-key-file` | Private key [shared by the pool](#one-encryption-key-per-pool). Default: a new key for this runner |
| `--config` | Identity file, also `GFCT_RUNNER_CONFIG`. Default: `~/.config/gfct-runner/config.json` |
| `--allow-insecure-http` | Accept plain HTTP to other hosts. For local tests only |

`gfct-runner keygen-encryption`

| Option | Meaning |
|---|---|
| `--out` | New private key file. The public key is printed on standard output |

`gfct-runner run`

| Option | Meaning |
|---|---|
| `--executor` | `docker`, `podman` or `sandbox-shell` |
| `--default-image` | Image of the jobs that do not choose one. Default: `ubuntu:24.04` |
| `--once`, `--ephemeral` | Exit after one job. Always on for a single-use runner |
| `--poll-timeout-secs` | Exit when no job arrived for this long |
| `--work-dir` | Parent of the job directories, also `GFCT_RUNNER_WORK_DIR` |
| `--config` | Identity file |

The exit code is 0 once the job's result has been reported, even when the job itself failed.

### Troubleshooting

| Message | Cause |
|---|---|
| `poll refused with HTTP 401` or `403` | The runner was removed, a single-use runner was already used, or the clock is off by more than 60 seconds |
| `the sandbox-shell executor requires…` | Register again with `--ephemeral` |
| `secret X is not encrypted for this runner's key` | The secret was sealed for another key |
| `… is accessible to other users` | Run `chmod 600` on the identity or key file |
| GitFacet shows `no secrets` next to a runner | It does not hold [the pool's key](#one-encryption-key-per-pool). Register it again with `--encryption-key-file` |
| `could not fetch the source` | The gateway is unreachable, or the single-use token has expired |

## Security boundaries

**Anyone who can change a workflow that your runner accepts can run code on it.** Plan the machine,
its network and its credentials accordingly.

### Isolation

Job containers use `--read-only`, `--cap-drop=ALL`, `--security-opt=no-new-privileges`,
`--pids-limit=512` and the runner's user id. The runner's identity and the container socket are never
mounted. A container still shares the host's kernel. For code you do not trust, use single-use VMs,
or a stronger container runtime such as gVisor.

What the runner does not do for you:

- **Network.** Jobs can reach whatever the machine can reach, including your internal network. Filter
  it with a firewall or a network policy.
- **Resources.** CPU, memory and disk are not limited per job. Set limits on the machine or the pod.
- **The Docker socket** gives its holder root on the machine. Dedicate the machine to CI, or use
  rootless Docker or rootless Podman.
- **`SIGKILL` or a power loss** stops the runner before it can clean up. With Docker, look for leftovers
  with `docker ps --filter label=com.gitfacet.runner.job`.

### Secrets

- Secrets arrive encrypted for the pool's key (NaCl sealed box) and are decrypted in memory only.
  The runner never writes them to disk and wipes its own buffers after use.
- Container jobs receive secrets through standard input. They do not appear in command lines, in
  `docker inspect` or in a file.
- A secret that is not declared for the job stops the job before any command runs.
- The runner refuses job variables and secrets that could change its own behavior, such as `PATH` or
  `LD_PRELOAD`.
- Logs are filtered before they leave the machine: every non-empty line of every secret, and every
  token of the job, becomes `[REDACTED]`. **The filter only recognizes exact values.** A job can still
  leak a secret by encoding it or by sending it over the network.

The Git token is single-use and is spent by the time the commands start. It stays in the environment
of the `git fetch` process, not on its command line or in the repository's configuration.

On Linux, the runner also blocks other processes of the same user from reading its memory.

### Cloud access without stored secrets

`GITFACET_ID_TOKEN` is a short-lived signed token (OpenID Connect) that identifies the job. Your cloud
provider can exchange it for temporary credentials, so no long-lived key is stored anywhere. Configure
GitFacet as an identity provider there, and restrict the trust rule to the exact audience and subject
you expect. For example, on AWS:

```bash
aws sts assume-role-with-web-identity --role-arn "$ROLE_ARN" --role-session-name ci \
  --web-identity-token "$GITFACET_ID_TOKEN"
```

## GitFacet Runner Protocol v1

Everything a third-party runner needs. "Must" marks a requirement for compatibility or safety.

### Conventions

- Requests are HTTPS `POST` with a JSON body (`Content-Type: application/json`). Do not follow
  redirects.
- Base64 is the standard alphabet with padding.
- Errors are JSON: `{ "error": "<code>" }`.
- Retry network failures, `408`, `429` and `5xx` with increasing delays. Do not retry other `4xx`.
- Ignore unknown response fields.

### 1. Register

`POST /api/v1/runner/register`, authenticated by the registration token in the body.

| Request field | Type | |
|---|---|---|
| `registration_token` | string | |
| `name` | string | |
| `ephemeral` | boolean | `true`: the runner can claim one job |
| `signing_public_key_b64` | string | Raw 32-byte Ed25519 public key |
| `encryption_public_key_b64` | string, optional | Raw 32-byte X25519 public key. The runner receives jobs with secrets only if it equals the pool's key |
| `labels` | string[], optional | Missing or empty: the runner takes any job of its pool. Otherwise it takes only jobs whose `runs_on` labels are all listed here |

Response `200`:

```json
{ "runner_id": "<uuid>", "pool_id": "<uuid>", "workspace_id": "<uuid>", "poll_interval_ms": 3000 }
```

### 2. Sign requests

Poll and claim must carry these headers:

| Header | Value |
|---|---|
| `X-GitFacet-Runner-Id` | `runner_id` |
| `X-GitFacet-Timestamp` | Unix time in seconds, within 60 seconds of the server's clock |
| `X-GitFacet-Nonce` | 16 random bytes in lowercase hexadecimal, new for every request and every retry |
| `X-GitFacet-Signature` | `ed25519=` followed by the base64 signature |

The signature covers these five lines, joined by a single line feed, with none at the end:

```text
POST
<path, such as /api/v1/runner/poll>
<timestamp>
<nonce>
<lowercase hexadecimal SHA-256 of the exact body bytes>
```

Test vector, for the private key made of bytes `00` to `1f`, path `/api/v1/runner/poll`, timestamp
`1766440000`, nonce `000102030405060708090a0b0c0d0e0f` and body `{}`:

```text
public key  A6EHv/POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg=
signature   n8OHXWibeLXN8mJ7WPIBwGURHOo+RGH6nNDZ+FWaw7YI1cs9U1eM952bncqi9uW19v12OEbMvPPhAcaV60zmCQ==
```

### 3. Poll

`POST /api/v1/runner/poll`, signed.

```json
{ "capabilities": { "docker": true, "arch": "x86_64", "os": "linux" } }
```

`capabilities` and each of its fields are optional. `gfct-runner` sends `x86_64` or `aarch64` for
`arch`, and `linux` or `macos` for `os`.

- `204`: no job. Wait about `poll_interval_ms`, with some randomness, then poll again.
- `200`: a job is reserved for this runner until `claim_deadline`.

```json
{ "job_id": "<ulid>", "lease_id": "<uuid>", "claim_deadline": "2026-12-22T21:00:00Z" }
```

### 4. Claim

`POST /api/v1/runner/claim`, signed, with the body `{ "job_id": "<ulid>", "lease_id": "<uuid>" }`.

- `4xx`: the claim is refused. Forget the job and go back to polling.
- `503`: GitFacet could not check the claim, for example during a short database or network outage
  (`ci_claim_unavailable`). The job is still waiting and the runner keeps its registration, even a
  single-use one. Retry with the same `lease_id` until `claim_deadline`, then go back to polling.

| Response field | Type | |
|---|---|---|
| `token` | string | Single-use Git token |
| `clone_url` | string | |
| `head_sha` | string | Revision of the source repository, 40 hexadecimal characters |
| `timeout_minutes` | number | 1 to 60 |
| `image` | string or null | Requested container image |
| `env` | object of strings | Plain variables |
| `commands_b64` | string | Bash script, base64 |
| `allowlist_json` | string[] | Names of the secrets the job may receive |
| `sealed_secrets` | object | Name to `{ "key_id": string, "ciphertext_b64": string }` |
| `id_token` | string | Given to the job as `GITFACET_ID_TOKEN` |
| `callback_token` | string | Authenticates the callback. Must not be given to the job |
| `callback_url` | string | |

### 5. Run the job

1. **Validate.** A runner must refuse the job, and report `failure`, when:
   - `timeout_minutes` is outside 1 to 60;
   - `image` is empty, starts with `-`, or contains whitespace or control characters;
   - a name in `env`, `allowlist_json` or `sealed_secrets` does not match `^[A-Z][A-Z0-9_]{0,63}$`;
   - such a name is reserved: `PATH`, `HOME`, or starting with `GITFACET_`, `GITHUB_`, `GIT_`, `LD_`,
     `DYLD_` or `BASH`; the proxy variables `HTTP_PROXY`, `HTTPS_PROXY`, `FTP_PROXY`, `ALL_PROXY` and
     `NO_PROXY`; and the shell's own `PWD`, `OLDPWD`, `SHLVL`, `SHELLOPTS`, `IFS`, `ENV`, `PS4`, `UID`,
     `EUID` and `PPID`;
   - `sealed_secrets` contains a name that is not in `allowlist_json`;
   - a secret cannot be decrypted.
2. **Decrypt.** Each `ciphertext_b64` is a NaCl sealed box (libsodium `crypto_box_seal`) for the
   runner's X25519 key, which is the pool's key. A name in `allowlist_json` without a sealed value is not an error. If a secret
   and a plain variable share a name, the secret wins.
3. **Fetch.** Authenticate to `clone_url` with HTTP Basic, user `gfct` and password `token`. Fetch
   `HEAD` once with depth 1. The gateway pins it to the claimed revision. The commit is filtered to
   what the job may read, so its id can differ from `head_sha`: do not compare them.
4. **Execute** the script with `bash -euo pipefail` in the repository root, for at most
   `timeout_minutes`. The environment must not contain anything from the host that the job was not
   given.
5. **Filter the log.** Replace every occurrence of `token`, base64(`gfct:` + `token`),
   `callback_token`, `id_token` and each non-empty line of each secret. Filter before cutting the log
   to its maximum size, and keep reading the output after that size so that the job does not fail.

### 6. Report

`POST <callback_url>` with `Authorization: Bearer <callback_token>`. This request is not signed.

```json
{ "conclusion": "success", "logs": "…" }
```

- `conclusion` is `success`, `failure`, `timed_out` or `cancelled`.
- `logs` is the filtered output, at most 1,048,576 bytes of UTF-8.

Report within `timeout_minutes` plus 5 minutes after the claim. GitFacet then considers the job lost.
A callback is accepted once: a `403` after a retry can mean that the first attempt succeeded.

## Develop the runner

`runner/` is a standalone Rust workspace.

```bash
cd runner
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
# Also run a job in a real container:
GFCT_TEST_IMAGE=debian:bookworm-slim GFCT_TEST_WORK_DIR=$PWD cargo test --test container -- --ignored
```
