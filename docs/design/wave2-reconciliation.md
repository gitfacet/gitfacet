# Réconciliation inter-chantiers — Vague 2A (`Wave 2A`)

Ce document fait foi **en complément** des trois plans de la Vague 1 ([`docs/security/remediation-plan.md`](../security/remediation-plan.md), [`docs/design/saas-multitenant-blueprint.md`](saas-multitenant-blueprint.md), [`docs/design/opus-work-packages.md`](opus-work-packages.md), [`docs/design/infra-iac-cicd-blueprint.md`](infra-iac-cicd-blueprint.md) et [`docs/design/opus-infra-package.md`](opus-infra-package.md)) partout où deux plans présentaient une divergence mineure ou un chevauchement de propriété.

## 1. Les 4 arbitrages d'alignement

1. **`infra/github-app/manifest.json` (Fable-Infra × Fable-Sec × Fable-Arch)** :
   - `"request_oauth_on_install": true` (pour que GitHub renvoie un `code` OAuth à l'installation, indispensable à la preuve anti-détournement `GET /user/installations` exigée par `SEC-09 §7.1` et `saas-multitenant-blueprint.md §4.3.4`).
   - `"default_events": ["repository"]` (pour recevoir les renommages, transferts, suppressions et passages en public d'un dépôt ; `installation` et `installation_repositories` restent implicites sur GitHub).
   - Ce fichier est verrouillé ; aucun ouvrier de la Vague 2A ne le modifie.

2. **Image Docker Web & exécuteur de migrations Postgres (Fable-Arch × Fable-Infra)** :
   - `web/Dockerfile`, `web/.dockerignore`, `web/db/migrate.mjs` et `web/railway.toml` appartiennent à **`opus-web-saas-v1`** (`web/**`).
   - `opus-infra-iac-v1` **ne crée pas** `infra/docker/web.Dockerfile` ni `infra/scripts/migrate.sh`. `.github/workflows/cd-saas.yml` construit l'image web depuis `web/Dockerfile` (contexte `web/`).

3. **Épinglage et sûreté des workflows GitHub Actions (Fable-Sec Lot A × Fable-Infra)** :
   - Tout workflow créé ou modifié (`ci.yml`, `cd-dist.yml`, `cd-railway.yml`, `cd-e2e-live.yml`, `infra-ci.yml`, `cd-saas.yml`) DOIT :
     - épingler chaque `uses:` à une **empreinte de commit exacte sur 40 caractères hexadécimaux** vérifiée par `gh api repos/<owner>/<action>/commits/<tag> --jq .sha`, jamais d'étiquette flottante ;
     - positionner `persist-credentials: false` sur `actions/checkout` (sauf le job isolé sans script de dépôt qui pousse sur `main` ou le verrou) ;
     - imposer `github.event.workflow_run.event == 'push'` et `github.event.workflow_run.head_repository.full_name == github.repository` sur tout `workflow_run` privilégié.

4. **Authentification OIDC fail-closed en OSS tout en préparant `gitfacet-saas` (`SEC-02`)** :
   - `OidcConfig` reste **strictement fermé par défaut** : en lecture d'environnement (`ProviderConfig::from_env` / `OidcConfig::from_env`), l'absence simultanée de `ORG_DOMAIN` et de `OIDC_ORG_ID` échoue au démarrage, sauf si `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1` est explicitement posé (usage bancs E2E).
   - En préparation du découpage modulaire et du multi-tenant (`Wave 2B/2C`), la structure de configuration OIDC expose en interne un champ programmatique `allow_multi_org: bool` initialisé à `false` (jamais lu depuis l'environnement en OSS), que seul le binaire SaaS positionnera quand la vérification d'appartenance est déléguée à `web` via `/api/internal/repo-token`.

---

## 2. Partition stricte des fichiers — Vague 2A (4 ouvriers `Opus 5.5 Medium` en parallèle)

| Ouvrier | Périmètre possédé (exclusif) | Notes de coordination |
|---|---|---|
| **`opus-web-saas-v1`** | `web/**`, `openspec/changes/saas-web-github-app/**` | Inclut `pg`, `web/db/migrate.mjs`, `0002_github_installations.sql` (contraintes E6), `lib/server/github-token.ts` scopé à un seul dépôt, OAuth/webhooks anti-hijack (`§7` + `§4.3`), `/api/internal/repo-token` durci (E1 SHA-256 `timingSafeEqual` >= 32 car., E2 4 Kio + JSON), CSP/HSTS (E4), `proxy.ts` fail-closed (E3), UI dépôts + commandes `gfct`, `web/Dockerfile`. |
| **`opus-cli-live-e2e-v1`** | `cli/**`, `tests/e2e/oidc/mock-idp.py`, `tests/e2e/live/**`, `tests/e2e/run-cd-live-github.sh`, `.github/workflows/cd-e2e-live.yml` | Applique tout `remediation-plan.md §5 (Lot D)` + `opus-infra-package.md §6 (Sous-lot C)`. Le prompt de première connexion (D11) ne bloque jamais quand l'entrée standard n'est pas un TTY (`!io::stdin().is_terminal()` ou `--yes`) afin que `run-oidc-e2e.sh` reste vert sans modification. Épinglage SHA 40 car. sur `cd-e2e-live.yml`. |
| **`opus-infra-iac-v1`** | `infra/**` *(sans modifier `infra/github-app/manifest.json`)*, `.github/workflows/infra-ci.yml`, `.github/workflows/cd-saas.yml`, `tests/e2e/smoke-deployed.sh`, `tests/e2e/run-saas-tenants.sh`, `.gitignore` | Applique `opus-infra-package.md` (`Sous-lots A, B (infra/envs/oss-demo), D, E (workflows IaC & App GitHub)`), **sauf** `web.Dockerfile`/`migrate.sh` (délégués à `web/`) et sans modifier `ci.yml`, `cd-railway.yml`, ni `verify-dist-and-workflows.sh` (réservés à `opus-sec-server-v1`). Ajoute `OIDC_MAX_LIFETIME_SECS=86400` + variable `oidc_org_id`/`org_domain` sur `oss-demo`. Épinglage SHA 40 car. sur `infra-ci.yml` et `cd-saas.yml`. |
| **`opus-sec-server-v1`** | `server/**`, `dist/**` *(hors `dist/release/**`)*, `.dockerignore`, `.github/workflows/{ci.yml,cd-dist.yml,cd-railway.yml}`, `.github/{dependabot.yml,CODEOWNERS}`, `deny.toml`, `.trivyignore`, `tests/e2e/run-security.sh`, `tests/e2e/security/**`, `tests/e2e/run-oidc-e2e.sh`, `tests/e2e/compose.yaml`, `tests/e2e/proxy-cases/**`, `tests/ci/verify-dist-and-workflows.sh`, `docs/security/audit-findings.md` | Applique `remediation-plan.md` complet (Lots A, B1–B5, C, F). Respecte la convention : code nouveau dans `limits.rs`, `gitcmd.rs`, `secret.rs`. Met à jour `cd-railway.yml` (A2 + migration workspace `Git Facet` `infra/scripts/railway-ids.sh` + fallback `RAILWAY_TOKEN` si défini). Prouve par TDD que `T-PUSH-01` échoue avant correctif et passe après. |

*Séquençage : dès la fusion de `opus-sec-server-v1` sur `main`, la Vague 2B (`Opus-Core`: `#22/#16/#23/#17`) puis la Vague 2C (`Opus-Pool`: `#15` `JoshPool` + `tenant-saas`) démarrent proprement sans aucun conflit sur `server/` ni `.github/workflows/`.*
