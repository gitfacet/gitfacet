## 1. Postgres (C1)

- [x] 1.1 Remplacer `@neondatabase/serverless` par `pg`, `lib/server/db.ts` (groupe de 5 connexions, `query`, `withTransaction`)
- [x] 1.2 `db/migrate.mjs` : verrou `pg_advisory_lock`, `schema_migrations`, empreintes SHA-256
- [x] 1.3 `db/migrations/0002_github_installations.sql` avec les contraintes SEC-24.3 et SEC-24.4
- [x] 1.4 Scripts `npm test`, `npm run migrate`, `scripts/ci.sh`, `scripts/test-migrations.sh`

## 2. Jetons et route interne (C2, lot E)

- [x] 2.1 `lib/github-app.ts` et `lib/server/github-token.ts` : jeton d'application RS256, jeton limité à un dépôt, cache
- [x] 2.2 `lib/repo-token.ts` : interface I4, validation SEC-24.3, coût constant
- [x] 2.3 Route interne : secret par empreintes, secret précédent, 32 caractères au moins, JSON de 4 Kio au plus
- [x] 2.4 `/api/health`

## 3. Installation (C3)

- [x] 3.1 `/api/github/install`, `/api/github/callback`, `/api/github/claim`
- [x] 3.2 `syncInstallation`
- [x] 3.3 `/api/github/webhook`
- [x] 3.4 Exclusions de `proxy.ts`, Clerk exigé partout ailleurs

## 4. Interface (C4)

- [x] 4.1 Routes d'organisation (`Origin`, `org:admin`)
- [x] 4.2 Tableau de bord, page de dépôt, `/connect/choose`
- [x] 4.3 Suppression de `/git-token`, explorateur des droits paramétré

## 5. Production (C5)

- [x] 5.1 `Dockerfile` autonome non-root, `.dockerignore`, `railway.toml`, `output: "standalone"`
- [x] 5.2 En-têtes de sécurité, vrai `cn()`, `shadcn` en dépendance de développement
- [x] 5.3 `.env.example`, `README.md` (GitHub App, Clerk, variables)
- [ ] 5.4 Vérifier V1, V2, V3 sur la GitHub App de préproduction (hors lot : nécessite la vraie application)
