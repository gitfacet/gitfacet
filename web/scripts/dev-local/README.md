# Local web app, no Railway or GitHub needed

Runs `web/` on your machine with its own Postgres, a fake GitHub API and a seeded workspace, so you
can sign in as an admin or a member and click through the app.

Prerequisites: Homebrew `postgresql` (`initdb`, `pg_ctl`, `psql`), Node 22+, OpenSSL, and
`npm ci` already run in `web/`.

```bash
bash web/scripts/dev-local/setup.sh   # creates web/.dev-local/, rebuilds and seeds the database
bash web/scripts/dev-local/dev.sh     # fake GitHub on :18090 + next dev on :3100
```

In Claude Code's desktop app, the `web-local` entry in `.claude/launch.json` runs `dev.sh`.
Rerun `setup.sh` whenever you want a clean database or have edited `fixtures.mjs`.

Several checkouts can each run their own: when port 15433 is taken, `setup.sh` picks the next free
Postgres port and keeps it on reruns (`DEV_PG_PORT` forces one). If the app can't get port 3100,
rerun `setup.sh` with `DEV_APP_URL` set to the address it gets, such as `http://localhost:3101`, or
sign-in fails.

## Who to sign in as

Open <http://localhost:3100/sign-in>. Every person's password is `PASSWORD` in
[`fixtures.mjs`](fixtures.mjs).

| Email | Workspace role | What you should see |
|---|---|---|
| `ada@acme.test` | owner (admin) | the workspace dashboard; reads every repository |
| `alice@acme.test` | member | the reader of `acme/engineering`, with a switcher to `acme/handbook` |
| `bob@acme.test` | member | the reader of `acme/handbook`, no switcher (one repository) |
| `carol@acme.test` | member | "Nothing to read yet": she's in no repository's directory |

`acme/finance` is readable by Ada only, and `acme/archive` isn't served, so neither shows up for
members.

Groups: `acme/handbook` and `acme/engineering` have some in `.org/groups/`. Open
<http://localhost:3100/acme/gh/acme/handbook/read/.org/groups> as Ada to edit them, or as Alice or
Bob for the read-only view, which doesn't list `@leads`'s grant on `people/`, a folder they can't
open. The diff shows before you commit; the commit itself fails locally (see below).

## What's fake

- **GitHub** ([`fake-github.mjs`](fake-github.mjs)) serves only the read endpoints the app uses:
  installation tokens, branch heads, trees and file contents, from `fixtures.mjs`. It refuses
  writes, so editing permissions, adding yourself and creating repositories fail locally.
  Connecting a new GitHub account doesn't work either.
- **Email**: there's no `BETTER_AUTH_API_KEY`, so sign-in codes and invitation links are printed in
  the dev server output.
- **Secrets**: `web/.dev-local/` holds generated local-only secrets, a throwaway GitHub App key and
  the Postgres data. It is gitignored; delete it to start from scratch (stop `dev.sh` first, then
  `pg_ctl -D web/.dev-local/pg stop`).
