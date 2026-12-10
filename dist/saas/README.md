# Image SaaS `gitfacet-saas`

Passerelle Git multi-locataire du SaaS GitFacet : une seule instance sert les dépôts de
plusieurs organisations Clerk. Pour chaque demande, elle demande au plan de contrôle `web` à
quel espace de travail appartient le dépôt, si la personne en est membre, et avec quel jeton
GitHub lire ce dépôt. Elle lance un `josh-proxy` par espace de travail actif (la « réserve de
josh »), chacun avec son propre cache sur disque.

| Fichier | Rôle |
|---|---|
| `../Dockerfile.saas` | image (contexte : racine du dépôt) |
| `entrypoint.sh` | prépare le volume en root, puis lance la passerelle en utilisateur `git` |
| `railway.toml` | réglages Railway du service `gateway` |
| `gitfacet-saas.example.env` | modèle des variables, sans aucun secret |

## 1. Topologie Railway

Un projet Railway par environnement (préproduction, production), chacun avec sa propre
GitHub App et ses propres secrets.

| Service | Construit depuis | Domaine public | Stockage | Contrôle de santé |
|---|---|---|---|---|
| `gateway` | `dist/Dockerfile.saas` | `git.gitfacet.com` (préproduction : `git-staging.gitfacet.com`) | volume monté sur `/cache/josh` | `/ready` |
| `web` | `web/Dockerfile` | `gitfacet.com` (préproduction : `staging.gitfacet.com`) | aucun | `/api/health` |
| Postgres | géré par Railway | aucun | géré | — |

- `gateway` appelle `web` par le réseau privé : `http://web.railway.internal:3000`. `web` doit
  écouter sur `::` (le réseau privé de Railway est en IPv6).
- `gateway` reste à **une seule instance** : un volume Railway ne se partage pas.
- `DATABASE_URL` n'est donné qu'à `web`. `INTERNAL_API_SECRET` est donné aux deux services,
  avec la même valeur.
- Réglage du service `gateway` dans Railway : chemin du fichier de configuration
  `dist/saas/railway.toml`, dossier racine = racine du dépôt.
- Les fichiers de déploiement continu du SaaS relèvent de l'issue #13.

## 2. Démarrage et droits

1. Le conteneur démarre en root.
2. `entrypoint.sh` crée au besoin `/cache/josh` et `/tmp/git-acl`, et les donne à
   l'utilisateur `git` (UID/GID 2001) s'ils ne lui appartiennent pas déjà : un volume
   Railway neuf appartient à root. Seule la racine du volume est reprise.
3. Il abandonne les droits root par `su-exec` (petit outil installé dans l'image, car l'image
   de josh n'en a pas qui sache changer d'utilisateur) et se remplace par `tini`, qui lance
   `gitfacet-saas`. `tini` est un petit programme de démarrage : resté processus n° 1, il
   ramasse les processus `git` orphelins laissés par un `josh-proxy` arrêté. Aucun processus
   ne reste en root.

Démarré directement en `--user 2001:2001`, le script lance la passerelle sans rien préparer.
Le conteneur fonctionne avec `--cap-drop=ALL` plus les seules capacités `CHOWN`, `SETUID` et
`SETGID` (nécessaires aux étapes 2 et 3).

## 3. Variables

Modèle complet : `gitfacet-saas.example.env`. Toute variable obligatoire manquante arrête le
démarrage avec un message qui la nomme, sans jamais afficher de secret.

### Identité (Clerk)

| Variable | Défaut | Rôle |
|---|---|---|
| `IDENTITY_PROVIDER` | `oidc` | seul `oidc` est accepté. `dev` arrête l'image avec « module absent de cette image : identity-dev » |
| `OIDC_ISSUER` | obligatoire | émetteur Clerk, en https |
| `OIDC_CLI_CLIENT_ID`, `OIDC_AUDIENCES` | l'un des deux obligatoire | destinataires acceptés des jetons |
| `OIDC_ORG_ID` | **vide** | doit rester vide en SaaS : la passerelle refuse de démarrer sinon |
| `OIDC_USER_CLAIM`, `OIDC_MAX_LIFETIME_SECS` | `email`, 3600 | comme l'image OSS (`dist/railway/README.md`) |
| `PUBLIC_URL` | obligatoire | adresse publique de la passerelle |

### Plan de contrôle `web`

| Variable | Défaut | Règle |
|---|---|---|
| `GITFACET_CONTROL_URL` | obligatoire | origine seule (sans chemin). https exigé, sauf hôte en `.railway.internal`, hôte local, ou `GITFACET_CONTROL_ALLOW_HTTP=1` |
| `INTERNAL_API_SECRET` | obligatoire | 32 caractères au moins, sans espace ; même valeur que `web` |
| `GITFACET_CONTROL_TIMEOUT_MS` | 3000 | 1 à 60 000 ; un seul nouvel essai sur erreur réseau |
| `GITFACET_MEMBERSHIP_TTL_SECS` | 60 | 1 à 300 : délai maximal de prise en compte d'un retrait de membre |
| `GITFACET_TOKEN_TTL_SECS` | 2700 | 60 à 2700 : durée maximale d'un jeton GitHub en mémoire (jamais sur disque) |

### Réserve de josh

| Variable | Défaut de l'image | Rôle |
|---|---|---|
| `JOSH_POOL_MAX_WORKERS` | 4 | nombre maximal de `josh-proxy` simultanés (1 à 64) |
| `JOSH_POOL_CACHE_DIR` | `/cache/josh` | un sous-dossier par espace de travail |
| `JOSH_POOL_IDLE_SECS` | 600 | inactivité avant arrêt d'un `josh-proxy` (le dossier reste) |
| `JOSH_POOL_BASE_PORT` | 18000 | début de la plage de 64 ports locaux des `josh-proxy` |
| `JOSH_POOL_DISK_HIGH_PCT`, `_LOW_PCT`, `_CRITICAL_PCT` | 80, 60, 95 | nettoyage du cache du plus ancien au plus récent entre le seuil haut et le seuil bas ; au-delà du seuil critique, refus d'un nouvel espace de travail |
| `JOSH_POOL_SPAWN_TIMEOUT_SECS`, `_ACQUIRE_TIMEOUT_SECS`, `_STOP_GRACE_SECS` | 30, 20, 10 | délais de démarrage, d'attente d'une place, d'arrêt |
| `JOSH_REMOTE` | `https://github.com` | amont des `josh-proxy` |
| `GITACL_REPACK_SOFT_PACKS`, `GITACL_REPACK_HARD_PACKS` | 20, 28 | entretien des paquets de chaque cache de josh |

## 4. Exploitation

- **Santé.** `/healthz` : le processus répond. `/ready` : identité prête, `web` répond sur
  `/api/health`, réserve prête (cache inscriptible, `josh-proxy` exécutable, disque sous le
  seuil critique). Aucun `josh-proxy` n'a besoin de tourner.
- **Alertes au journal** (lignes `ALERTE`) : secret partagé refusé par `web` (401), disque au
  seuil critique, aucun port libre pour un `josh-proxy`.
- **Révocation.** Retrait d'un membre, dépôt désactivé, installation GitHub suspendue : pris en
  compte en `GITFACET_MEMBERSHIP_TTL_SECS` au plus (60 s par défaut).
- **Perte du volume.** Sans conséquence fonctionnelle : le premier clone de chaque espace de
  travail reconstruit son cache.
- **Risque connu.** `josh-proxy` écoute sur toutes les interfaces du conteneur : les autres
  services du même projet Railway peuvent joindre ses ports par le réseau privé (point ouvert
  O4 du plan directeur).

## 5. Vérification

| Commande | Rôle |
|---|---|
| `docker build -f dist/Dockerfile.saas -t gitfacet-saas:test .` | construction |
| `bash tests/e2e/run-multitenant-e2e.sh` | banc hermétique : isolation entre deux organisations (M01 à M12) |
| `bash tests/e2e/run-saas-live-smoke.sh` | contrôle d'une instance déployée (`GITFACET_LIVE_URL`, `GITFACET_LIVE_TOKEN_A`, `GITFACET_LIVE_TOKEN_B`) ; sans elles : `SKIP` |
