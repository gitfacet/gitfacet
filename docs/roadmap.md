# Feuille de route — MVP Serverless `skills` → Produit complet

## Choix MVP : simplicité maximale

- **1 seul repo GitHub privé** comme unique source de vérité (zéro PostgreSQL, zéro Redis, zéro volume persistant).
- **1 seule image Docker open source** déployable en **serverless** (Google Cloud Run ou Fly.io scale-to-zero) configurée par **5 variables d'environnement** (dont la connexion OpenID Connect (OIDC, le protocole standard « Se connecter avec Google ») avec Google Workspace).
- **Premier périmètre : `skills`** (fichiers texte légers sans cache externe, seuils visés dans le tableau de la Phase 0, pas de gros binaires dès le jour 1).
- **Écriture directe sur `main` en Phase 1** (création d'utilisateur / partage = commit direct sur `main` par l'admin) ; **Change Requests / PRs en Phase 2**.

---

## Phase 0 — PoC technique de validation (3 à 5 jours)

**Objectif :** lever les 3 risques techniques réels sur un dépôt GitHub de test avant d'écrire l'UI.

**État au 8 décembre 2026.** Banc `tests/phase0/` (22 scénarios sur un vrai josh-proxy `r26.08.28`, version épinglée dans `tests/phase0/versions.env`), lancé avec le faux fournisseur d'identité par `tests/run.sh`.

- [x] **Test 1 — Roundtrip `josh-core` sur `:rev` + `no-splice` :**
  - Filtre vérifié pour un droit accordé au commit `G` : `:~(history="no-splice")[:rev(<G:[::company-brain/],_:[::company-brain/,::rh/])]` (règles d'écriture : `permissions-spec.md` §6). La forme `:rev(<=SHA:empty)` prévue au départ est refusée par josh.
    1. Le partage fait un **fast-forward pur** sans historique antérieur (scénario 06).
    2. Le `git push` à travers la vue coupée réussit, avec le même identifiant de commit côté client et côté serveur (scénarios 04 et 07).
    3. Révocation : un clone existant reçoit une mise à jour forcée et ne télécharge que quelques centaines d'octets (356 o, scénario 08) sur un petit dépôt avec une période d'accès récente. Exception mesurée par le scénario 22 : quand le dossier retiré était lisible depuis le début de l'historique, aucun commit n'est commun avec l'ancienne copie, qui retélécharge presque toute sa vue, autant qu'un clone neuf (43 Mio, soit environ 45 Mo, sur un dépôt de 47 Mio, soit environ 50 Mo ; 1 Mio = 1 048 576 octets). Le clone partiel `--filter=blob:none` n'est pas pris en charge par josh (scénario 12).
  - Constats à intégrer au MVP : durcissement de josh contre la demande d'objets par identifiant, push hors vue ignoré en silence par josh (le contrôle doit être fait par la passerelle), coupure sûre seulement sur un historique linéaire (`permissions-spec.md` §4 et §6).
  - Résultats des scénarios 13 à 19 qui changent la conception :
    - **Période sans accès** (13) : elle s'écrit `<G:empty` ; seule la dernière période d'accès doit être écrite, sinon les anciennes restent visibles, et un clone fait pendant une période antérieure ne peut plus avancer en rapide (fast-forward) après un nouvel octroi.
    - **« Tout sauf »** (14, 15) : `:exclude[…]` seul suffit, aussi avec la coupure dans le temps ; un dossier ouvert dans un dossier fermé s'écrit par exclusion puis ré-inclusion.
    - **Toutes les branches annoncées** (16) : josh sert à travers une vue toutes les branches et étiquettes du dépôt, et une branche créée avant un octroi et non fusionnée échappe à la coupure (fuite). Aucune option de josh ne limite à `main` ; la passerelle ne doit servir que `main`, et refuser un push vers une autre branche, que josh accepte.
    - **Écrasement d'un dossier caché** (17) : avec une exclusion écrite avec barre finale (`:exclude[::rh/direction/]`), un fichier poussé nommé `rh/direction` remplace le dossier caché dans GitHub. Sans barre finale (`:exclude[::rh/direction]`), même vue et push ignoré. Lien symbolique transmis tel quel ; sous-module ignoré en silence.
    - **Vue épinglée et garde au push** (18) : l'adresse `…/depot.git@<identifiant de commit de 40 caractères><filtre>.git` sert la vue d'un commit précis, et un push par cette adresse est refusé si `main` a bougé. C'est le moyen de lier la vue servie et l'écriture au calcul des droits.
    - **`-o force`** (18) : cette option de push fait forcer l'écriture par josh dans GitHub et efface des commits cachés, voire tout l'historique ; josh accepte les options de push de tout client. La passerelle ne doit jamais les transmettre.
    - **Limite de paquets** (19) : chaque clone ajoute un fichier de paquet (fichier où Git range ses objets compressés) dans le dépôt interne de josh, chaque push deux ; au-delà de 32, tout push échoue, **mais le push déclaré en échec est écrit dans GitHub**. Remède vérifié à chaud : regroupement `git repack -d -n -l --cruft` (commande complète dans `tests/phase0/README.md`) ; `git repack -a -d` sans `--cruft` corrompt josh.
- [ ] **Test 2 — Cold start serverless (0 cache externe) :** mesuré seulement en local : 0,59 s pour le premier clone après démarrage à vide, sur un dépôt de 47 Mio (environ 50 Mo) et 250 commits, en réseau Docker (scénario 11). Ce n'est pas une mesure Cloud Run. Reste à mesurer sur Cloud Run ou Fly avec GitHub réel :
  - Déployer un conteneur minimal sur **Google Cloud Run** (ou Fly scale-to-zero) devant un repo GitHub simulé (50 Mo / 1 000 commits puis 200 Mo / 3 000 commits) et mesurer : temps de cold start `/tmp`, latence warm `pull`/`push`, pic RAM.
- [ ] **Test 3 — Concurrence `main` (reste à faire) :**
  - Vérifier le retry court côté proxy quand 10 agents poussent simultanément sur des dossiers disjoints vers GitHub.

**Seuils visés** (hypothèses à mesurer par le test 2 ; ce tableau est la seule référence chiffrée des documents) :

| Grandeur | Valeur visée |
|---|---|
| Taille du dépôt servi sans cache persistant | < 200 Mo |
| Seuil au-delà duquel un cache persistant devient nécessaire | environ 1 Go ou 20 000 commits |
| Démarrage à froid (premier lancement du conteneur après une période d'inactivité) | < 5 s, mesuré sur 50 Mo puis 200 Mo |
| Réponse à chaud (`pull` / `push`) | < 500 ms |

Ces valeurs sont des hypothèses de performance à mesurer, pas des limites imposées aux utilisateurs : les seules limites imposées sont celles de GitHub (fichier de plus de 100 Mio et push de plus de 2 Gio refusés ; 1 Mio = 1 048 576 octets, 1 Gio = 1 024 Mio), décision D26 de [`openspec/changes/mvp-phase-1/design.md`](../openspec/changes/mvp-phase-1/design.md).

**Critère Go / No-Go :** tests 1–3 verts et seuils du tableau ci-dessus atteints.

---

## Phase 1 — MVP Open Source Serverless sur `skills` (2 semaines)

- [ ] **Image Docker unique** (`git-acl`, Rust + front-end statique embarqué) déployable en 1 commande sur Cloud Run / Fly / Docker.
- [ ] **Connexion OIDC avec Google Workspace** par variables d'env (`GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, `ORG_DOMAIN`, `GITHUB_REPO`, `GITHUB_TOKEN`) + jeton court pour `git` (credential helper / page token).
  - *Note (MVP, échange du 9/12/2026)* : l'identité devient une brique interchangeable que la passerelle interroge à chaque requête (« qui a fait cette requête ? ») : fournisseur `oidc` (Google Workspace) par défaut, fournisseur `dev` (le mot de passe est l'identifiant, développement local seulement) ; une CLI fournit le jeton à `git`. Les variables sont renommées (`OIDC_*`, `UPSTREAM_*`). Référence : [`design.md`](../openspec/changes/mvp-phase-1/design.md), section 3, et capacités `identite` et `cli`.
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
