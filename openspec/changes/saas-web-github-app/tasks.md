## 1. Postgres (C1)

- [x] 1.1 Replace `@neondatabase/serverless` with `pg`, `lib/server/db.ts` (pool of 5 connections, `query`, `withTransaction`)
- [x] 1.2 `db/migrate.mjs`: `pg_advisory_lock` lock, `schema_migrations`, SHA-256 digests
- [x] 1.3 `db/migrations/0002_github_installations.sql` with constraints SEC-24.3 and SEC-24.4
- [x] 1.4 Scripts `npm test`, `npm run migrate`, `scripts/ci.sh`, `scripts/test-migrations.sh`

## 2. Tokens and internal route (C2, batch E)

- [x] 2.1 `lib/github-app.ts` and `lib/server/github-token.ts`: RS256 application token, token limited to one repository, cache
- [x] 2.2 `lib/repo-token.ts`: interface I4, SEC-24.3 validation, constant cost
- [x] 2.3 Internal route: secret by digests, previous secret, 32 characters at least, JSON of 4 KiB at most
- [x] 2.4 `/api/health`

## 3. Installation (C3)

- [x] 3.1 `/api/github/install`, `/api/github/callback`, `/api/github/claim`
- [x] 3.2 `syncInstallation`
- [x] 3.3 `/api/github/webhook`
- [x] 3.4 `proxy.ts` exclusions, Clerk required everywhere else

## 4. Interface (C4)

- [x] 4.1 Organization routes (`Origin`, `org:admin`)
- [x] 4.2 Dashboard, repository page, `/connect/choose`
- [x] 4.3 Removal of `/git-token`, parameterized permissions explorer

## 5. Production (C5)

- [x] 5.1 Standalone non-root `Dockerfile`, `.dockerignore`, `railway.toml`, `output: "standalone"`
- [x] 5.2 Security headers, real `cn()`, `shadcn` as a development dependency
- [x] 5.3 `.env.example`, `README.md` (GitHub App, Clerk, variables)
- [ ] 5.4 Check V1, V2, V3 on the staging GitHub App (outside the batch: requires the real application)
