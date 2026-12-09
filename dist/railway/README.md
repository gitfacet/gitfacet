# Déployer git-acl sur Railway

Railway construit et exécute directement `dist/Dockerfile` en mode tout-en-un : un seul
conteneur contient josh-proxy durci (écoute locale sur le port 18000) et la passerelle, qui
écoute sur le port fourni par Railway (`PORT`). L'image n'est jamais publique.

Chaîne de livraison :

1. `.github/workflows/cd-railway.yml` se lance après une réussite de `ci.yml` sur `main` (ou
   manuellement) et déploie directement le dépôt vers Railway (`railway up --ci`) à partir de
   `dist/Dockerfile`, sans avoir besoin d'identifiants GHCR côté Railway.
2. En parallèle, `.github/workflows/cd-image.yml` construit `dist/Dockerfile` (amd64 + arm64) et
   pousse l'image privée sur le registre de conteneurs GitHub (GHCR) pour les déploiements
   Docker/Compose.

## 1. Créer le service

1. Nouveau service Railway rattaché au projet, avec `dockerfilePath = "dist/Dockerfile"` (aucun
   identifiant GHCR n'est nécessaire puisque le build part directement de `dist/Dockerfile` via
   `cd-railway.yml`).
2. **Config-as-code** (Settings) : chemin `dist/railway/railway.toml`.
3. Exposer le service sur un domaine public (Settings → Networking) ; Railway fournit `PORT`.

## 2. Variables du service

| Variable | Obligatoire | Rôle |
|---|---|---|
| `IDENTITY_PROVIDER` | oui | `oidc`. (`dev` accepte n'importe qui sans contrôle : jamais en production.) |
| `OIDC_ISSUER` | oui | Adresse https du fournisseur d'identité, ex. `https://accounts.google.com`. |
| `OIDC_AUDIENCES` | oui | Destinataires admis des jetons (champ `aud`), séparés par des virgules. |
| `OIDC_CLI_CLIENT_ID` | non | Identifiant du client OAuth de la CLI `gfct` ; doit figurer dans `OIDC_AUDIENCES`. |
| `ORG_DOMAIN` | selon fournisseur | Requis pour certains fournisseurs (ex. Google) : domaine des emails acceptés ; facultatif pour d'autres (ex. Clerk). |
| `OIDC_ORG_ID` | non | Clerk seulement : n'accepter que les jetons de cette organisation. |
| `PUBLIC_URL` | conseillé | Adresse publique de la passerelle (ex. `https://git-acl.up.railway.app`), annoncée à la CLI. |
| `GITHUB_REPO` ou `GITACL_REPO` | oui | Dépôt protégé, `owner/repo` (une URL GitHub complète est aussi acceptée). |
| `GITHUB_TOKEN` ou `GITACL_UPSTREAM_TOKEN` | oui si dépôt privé ou push | Jeton de service sur ce dépôt avec accès en lecture (et écriture `contents: write` pour autoriser `git push` vers l'amont). |
| `JOSH_REMOTE` | non | Amont de josh-proxy, défaut `https://github.com`. |

Réglages fins, rarement utiles : `GITACL_BRANCH` (branche des règles, défaut `main`),
`JOSH_INTERNAL_PORT` (port local de josh, défaut 18000, doit différer de `PORT`),
`RUST_LOG` (verbosité, défaut `info`). La liste complète est dans `server/README.md`.

Disque : le cache de josh-proxy (`/tmp/josh-data`) et l'état de la passerelle
(`/tmp/git-acl`) sont éphémères ; ils se reconstruisent au démarrage. Si vous montez un volume
Railway pour garder le cache, il doit être accessible en écriture à l'utilisateur `git`
(UID 2001).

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
| `RAILWAY_TOKEN` | `cd-railway.yml` | Jeton de projet Railway (Project Token, utilisé par `railway up --ci`). |
| `RAILWAY_SERVICE_ID` | `cd-railway.yml` | Identifiant du service (Settings du service, ou `Ctrl/Cmd+K` → « Copy Service ID »). |
| `RAILWAY_ENVIRONMENT_ID` | `cd-railway.yml` | Identifiant de l'environnement (ex. `production`). |

Si l'un des trois secrets `RAILWAY_*` manque, `cd-railway.yml` l'annonce et se termine en
succès sans rien déployer.

`cd-image.yml` n'a besoin d'aucun secret : il pousse avec le jeton intégré `GITHUB_TOKEN`
(droit `packages: write`). Le paquet GHCR hérite de la visibilité du dépôt ; s'il apparaît
public, le workflow échoue. Ne jamais le rendre public (Package settings → Danger Zone).

## 5. Déployer manuellement

Actions → `cd-railway` → Run workflow (avec un `message` de déploiement facultatif).
