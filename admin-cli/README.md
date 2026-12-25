# gfct-admin: GitFacet's own command line

For the people who run GitFacet: approve new accounts, manage enrollments, list
every workspace. Customers use [`gfct`](../cli/README.md), which has none of
these commands. This program is internal: it is not published, and
`dist/assemble-public.sh` keeps it out of the public repository.

## Install

From the root of this repository:

```bash
cargo install --locked --path admin-cli
```

Or build it without installing, as `admin-cli/target/release/gfct-admin`:

```bash
cargo build --release --locked --manifest-path admin-cli/Cargo.toml
```

## Sign in

`gfct-admin` has no sign-in of its own: it uses the profiles of `gfct`.

```bash
gfct auth login --url https://git.gitfacet.com --device --profile <admin>
```

The account must be a platform admin of GitFacet. The server checks it on every
call and answers "not found" to anyone else.

## Commands

```bash
gfct-admin pending                                         # accounts waiting for approval, newest first
gfct-admin approve --email ada@acme.test                   # let one create a workspace, and email them

gfct-admin enrollment list                                 # newest first
gfct-admin enrollment create --email bob@acme.test --note "Pilot"
gfct-admin enrollment resend <id>                          # email the link again, with a fresh validity
gfct-admin enrollment revoke <id>                          # as long as it has no workspace

gfct-admin workspace list                                  # every workspace, its owners and its size
```

An enrollment lets one person create one workspace. `approve` creates one for
someone who already has an account, with the note "Approved self-signup" unless
you give `--note`. `approve` and `enrollment create` both print the link; with
`--no-email` they send nothing, so share it yourself.

Every command accepts:

- `--json`: the API's answer, or an object with `error` and `message` and a nonzero exit status.
- `--profile`, `-p` (else `GF_PROFILE`): which profile to act as.
- `--url`: which gateway's sign-in to use, when you have several.
- `--api-url` (else `GF_API_URL`): the web address, when the gateway does not lead to it.

## Development

Sign-in, the credential store (`~/.config/gitfacet/hosts.json`, or
`GF_CONFIG_DIR`) and the API client come from the library of `cli/`. When the
version or the dependencies of `cli/` change, refresh `admin-cli/Cargo.lock` in
the same pull request (`cargo check --manifest-path admin-cli/Cargo.toml`), or
the `admin-cli-rust` check fails on `--locked`.

```bash
npx turbo run admin-cli-rust
```
