# Feuille de route — MVP Serverless `skills` → Produit complet

## Choix MVP : simplicité maximale

- **1 seul repo GitHub privé** comme unique source de vérité (zéro PostgreSQL, zéro Redis, zéro volume persistant).
- **1 seule image Docker open source** déployable en **serverless** (Google Cloud Run ou Fly.io scale-to-zero) configurée par **5 variables d'environnement** (dont la connexion OpenID Connect (OIDC, le protocole standard « Se connecter avec Google ») avec Google Workspace).
- **Premier périmètre : `skills`** (fichiers texte légers sans cache externe, seuils visés dans le tableau de la Phase 0, pas de gros binaires dès le jour 1).
- **Écriture directe sur `main` en Phase 1** (création d'utilisateur / partage = commit direct sur `main` par l'admin) ; **Change Requests / PRs en Phase 2**.

---

## Phase 0 — PoC technique de validation (3 à 5 jours)

**Objectif :** lever les 3 risques techniques réels sur un dépôt GitHub de test avant d'écrire l'UI.

- [ ] **Test 1 — Roundtrip `josh-core` sur `:rev(<=M2:empty)` + `no-splice` :**
  - Vérifier sur `M1..M7` (Alice, Bob, Carole, commit mixte `M2`) que :
    1. Le partage à `M3` fait un **fast-forward pur** (`A1`/`A2` intacts) sans historique `< M3`.
    2. Le `git push` d'Alice après `M3` (à travers `:rev(<=M2:empty)` + `no-splice`) réussit en roundtrip SHA identique.
    3. La révocation à `M6` retire `bob.md` de `M3..M6` et que `git fetch --filter=blob:none` ne transfère que quelques Ko.
- [ ] **Test 2 — Cold start serverless (0 cache externe) :**
  - Déployer un conteneur minimal sur **Google Cloud Run** (ou Fly scale-to-zero) devant un repo GitHub simulé (50 Mo / 1 000 commits puis 200 Mo / 3 000 commits) et mesurer : temps de cold start `/tmp`, latence warm `pull`/`push`, pic RAM.
- [ ] **Test 3 — Concurrence `main` :**
  - Vérifier le retry court côté proxy quand 10 agents poussent simultanément sur des dossiers disjoints vers GitHub.

**Seuils visés** (hypothèses à mesurer par le test 2 ; ce tableau est la seule référence chiffrée des documents) :

| Grandeur | Valeur visée |
|---|---|
| Taille du dépôt servi sans cache persistant | < 200 Mo |
| Seuil au-delà duquel un cache persistant devient nécessaire | environ 1 Go ou 20 000 commits |
| Démarrage à froid (premier lancement du conteneur après une période d'inactivité) | < 5 s, mesuré sur 50 Mo puis 200 Mo |
| Réponse à chaud (`pull` / `push`) | < 500 ms |

**Critère Go / No-Go :** tests 1–3 verts et seuils du tableau ci-dessus atteints.

---

## Phase 1 — MVP Open Source Serverless sur `skills` (2 semaines)

- [ ] **Image Docker unique** (`git-acl`, Rust + front-end statique embarqué) déployable en 1 commande sur Cloud Run / Fly / Docker.
- [ ] **Connexion OIDC avec Google Workspace** par variables d'env (`GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, `ORG_DOMAIN`, `GITHUB_REPO`, `GITHUB_TOKEN`) + jeton court pour `git` (credential helper / page token).
- [ ] **Compilateur `.org/admins.yaml`, `.org/groups/*.yaml` et `**/.permissions`** :
  - Indexation des epochs en RAM/`/tmp`.
  - Calcul `birth_commit(u, path)` → filtre `josh-core`.
  - Format `.permissions` v2 : surcharges par fichier `files:` (`::fichier` / `:exclude[::fichier]`), validation par `docs/permissions.schema.json`.
  - Endpoint `explain(user, path)`.
- [ ] **Moteur `pre-receive` :**
  - Contrôles `read` / `write` / `admin` + `owners` de groupes.
  - Protection des sous-dossiers cachés `inherit: false` (`403`).
  - Validation YAML + garde frontière ACL sur commits mixtes + retry court sur `main`.
  - Diff sémantique de `.permissions` (`admin` dossier vs `admin` fichier) + rejet des entrées `files:` orphelines.
- [ ] **Front-end Web de Phase 1 (embarqué dans le même Docker) :**
  - Arborescence filtrée par `Perm(HEAD, user)` + rendu Markdown.
  - Écran admin simple : ajouter/retirer un utilisateur ou un groupe, partager/révoquer un dossier (= commit direct sur `main`).
  - Vue audit `explain` (« pourquoi X a accès à ce dossier »).

---

## Phase 2 — Change Requests & Gouvernance (3 semaines)

- [ ] **Change Requests (PRs) natives dans le front-end Web** avec respect strict des droits d'accès (un reviewer ne voit que les fichiers de la Change Request auxquels il a accès).
- [ ] **Activation `push_mode: pr`** dans `.permissions` pour les dossiers sensibles (`skills/`, `.org/`, `hr/private/`).
- [ ] **Historique visuel, diffs et revert 1 clic** dans l'interface Web.

---

## Phase 3 — Extension « Company Brain » complet (gros repos & gros fichiers)

- [ ] **Accélération cold start pour gros repos (au-delà d'environ 1 Go ou 20 000 commits, voir Phase 0) :** option `CACHE_BUCKET=gs://...` ou `s3://...` qui sauvegarde/restaure un snapshot du `/tmp` sans changer l'architecture serverless ni ajouter de base de données.
- [ ] **Gros fichiers sous ACL :** interception `/info/lfs/objects/batch` + pointeurs S3 / Google Drive contrôlés par `Perm(HEAD, user)` (URLs pré-signées 60 s).
- [ ] **Support `history_on_grant: full`** pour le code source et les apps internes + connecteurs IdP supplémentaires (Okta, GitHub, Microsoft Entra).
