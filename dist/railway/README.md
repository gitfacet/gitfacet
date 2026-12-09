# Déployer git-acl sur Railway

Railway construit et exécute le dossier distribuable autonome `dist/release/` en mode
tout-en-un : un seul conteneur contient josh-proxy durci (écoute locale sur le port 18000) et
la passerelle, qui écoute sur le port fourni par Railway (`PORT`). Aucune image n'est publiée
publiquement.

Chaîne CI/CD en 3 étapes :

1. **CI (`.github/workflows/ci.yml`)** : exécute les tests Rust (`server/`, `cli/`), les bancs
   E2E (`phase0`, `idp`, `e2e-core`), l'assemblage de contrôle via `dist/assemble.sh`, le
   `docker build` et le smoke test conteneur, sans rien publier ni déployer.
2. **CD étape 1 (`.github/workflows/cd-dist.yml`)** : après réussite de `ci` sur `main`,
   assemble le dossier distribuable autonome (`server/` isolé, `Dockerfile`, `entrypoint.sh`,
   `railway.toml`, `versions.env`, `docker-compose.yml`, `git-acl.example.env`,
   `DIST_MANIFEST.txt`), vérifie sa construction Docker, publie l'artefact `dist-release` et
   synchronise `dist/release/` sur `main` (simulant le futur dépôt de publication privé).
3. **CD étape 2 (`.github/workflows/cd-railway.yml`)** : après réussite de `cd-dist` sur `main`
   (ou manuellement via `workflow_dispatch`), déploie **uniquement** ce dossier autonome vers
   Railway via `railway up --ci --path-as-root ... dist/release`.

## 1. Créer le service

1. Nouveau service Railway rattaché au projet, avec `dockerfilePath = "Dockerfile"` (à la racine
   du dossier autonome `dist/release/`, aucun identifiant de registre externe n'est requis).
2. **Healthcheck** : `/ready` (délai 60 s, `restartPolicyType = "ON_FAILURE"`), déjà repris dans
   `dist/release/railway.toml` généré depuis `dist/railway/railway.toml`.
3. Exposer le service sur un domaine public (Settings → Networking) ; Railway fournit `PORT`.

## 2. Variables du service

| Variable | Obligatoire | Rôle |
|---|---|---|
| `IDENTITY_PROVIDER` | oui | `oidc`. (`dev` accepte n'importe qui sans contrôle : jamais en production.) |
| `OIDC_ISSUER` | oui | Adresse https du fournisseur d'identité, ex. `https://accounts.google.com`. |
| `OIDC_AUDIENCES` | oui (ou `OIDC_CLI_CLIENT_ID`) | Destinataires admis des jetons (champ `aud`), séparés par des virgules. |
| `OIDC_CLI_CLIENT_ID` | non | Identifiant du client OAuth de la CLI `gfct` ; doit figurer dans `OIDC_AUDIENCES`. |
| `ORG_DOMAIN` | l'un des deux | Domaine des emails acceptés (obligatoire avec Google). |
| `OIDC_ORG_ID` | l'un des deux | Clerk : n'accepter que les jetons de cette organisation. Sans `ORG_DOMAIN` ni `OIDC_ORG_ID`, la passerelle refuse de démarrer. |
| `PUBLIC_URL` | oui | Adresse publique de la passerelle (ex. `https://git-acl.up.railway.app`), annoncée à la CLI. |
| `GITHUB_REPO` ou `GITACL_REPO` | oui | Dépôt protégé, `owner/repo` (une URL GitHub complète est aussi acceptée). |
| `GITHUB_TOKEN` ou `GITACL_UPSTREAM_TOKEN` | oui si dépôt privé ou push | Jeton de service sur ce dépôt avec accès en lecture (et écriture `contents: write` pour autoriser `git push` vers l'amont). |
| `JOSH_REMOTE` | non | Amont de josh-proxy, défaut `https://github.com`. |

Réglages fins, rarement utiles : `GITACL_BRANCH` (branche des règles, défaut `main`),
`JOSH_INTERNAL_PORT` (port local de josh, défaut 18000, doit différer de `PORT`),
`RUST_LOG` (verbosité, défaut `info`), limites `GITACL_MAX_PUSH_BYTES`, `GITACL_MAX_CONCURRENT_PUSHES`,
`GITACL_PUSHES_PER_MINUTE`, `GITACL_GIT_TIMEOUT_SECS`. La liste complète est dans `server/README.md`.

Disque : le cache de josh-proxy (`/tmp/josh-data`) et l'état de la passerelle
(`/tmp/git-acl`) sont éphémères ; ils se reconstruisent au démarrage. Si vous montez un volume
Railway pour garder le cache, il doit être accessible en écriture à l'utilisateur `git`
(UID 2001).

## Durcissement de l'image

- Compte `git` numérique (UID 2001), aucun programme setuid, paquets Alpine mis à jour à la
  construction ; `/healthz` et `/ready` répondent sans authentification et sans cache.
- josh-proxy n'écoute que sur `127.0.0.1` ; seule la passerelle est exposée.
- Avec `docker compose` (`dist/docker-compose.yml`) : système de fichiers en lecture seule,
  `/tmp` en mémoire sans droit d'exécution, toutes les capacités Linux retirées,
  `no-new-privileges`, limites de processus et de mémoire. Pour un gros dépôt, montez un volume
  nommé sur `/tmp/josh-data`.
- L'artefact `dist-release` porte `DIST_SHA256SUMS` ; `cd-railway` vérifie chaque empreinte
  avant de déployer et ne ré-assemble rien.

## 3. Contrôle de santé : `/ready` et non `/healthz`

- **`/ready`** (choisi dans `railway.toml`) répond 200 seulement quand la passerelle peut
  réellement servir : josh-proxy joignable et vérifié durci, clés du fournisseur d'identité
  chargées. Sinon 503. Railway attend ce 200 (60 s au plus) avant d'envoyer le trafic au
  nouveau déploiement ; l'ancien reste en service tant que le nouveau n'est pas prêt.
- **`/healthz`** dit seulement « le processus répond », même si josh-proxy ou le fournisseur
  d'identité sont indisponibles. Il conviendrait à un contrôle de vivacité, que Railway ne
  fait pas : son contrôle ne sert qu'à valider un déploiement, d'où `/ready`.

Si la passerelle ou josh-proxy s'arrête, le conteneur sort en erreur et Railway le redémarre
(`ON_FAILURE`, 10 essais).

## 4. Secrets GitHub Actions

À créer dans le dépôt (Settings → Secrets and variables → Actions) :

| Secret | Utilisé par | Rôle |
|---|---|---|
| `RAILWAY_API_TOKEN` | `cd-railway.yml` | Jeton d'espace de travail : les identifiants sont retrouvés par nom (variable `RAILWAY_PROJECT_NAME`, défaut `gitfacet-oss-demo`). Prioritaire sur les trois suivants. |
| `RAILWAY_TOKEN` | `cd-railway.yml` | Jeton de projet Railway (Project Token, utilisé par `railway up --ci`). |
| `RAILWAY_SERVICE_ID` | `cd-railway.yml` | Identifiant du service (Settings du service, ou `Ctrl/Cmd+K` → « Copy Service ID »). |
| `RAILWAY_ENVIRONMENT_ID` | `cd-railway.yml` | Identifiant de l'environnement (ex. `production`). |

Les secrets se rangent dans l'environnement GitHub `production` (le job `deploy` y est
rattaché : on peut y exiger une approbation). Sans `RAILWAY_API_TOKEN` ni les trois autres,
`cd-railway.yml` l'annonce et se termine en succès sans rien déployer.

## 5. Déployer manuellement

- **Reconstruire et publier `dist/release/`** : Actions → `cd-dist` → Run workflow (depuis `main` seulement).
- **Déployer `dist/release/` sur Railway** : Actions → `cd-railway` → Run workflow, depuis `main`
  seulement (avec un `message` de déploiement facultatif).
