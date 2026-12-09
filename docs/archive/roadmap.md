> **Document archivé le 9 décembre 2026 — ne fait plus foi.** Remplacé par l'état d'avancement de [`docs/README.md`](../README.md) et les ADR [`docs/adr/`](../adr/README.md). Les résultats de la Phase 0 restent valables ; les choix « OIDC seulement » et « image publique GHCR » ne le sont plus. Index : [`docs/archive/README.md`](README.md).

# Feuille de route — `git-acl` / GitFacet

## Choix d'architecture & Streams actifs (9 déc. 2026)

- **1 seul binaire serveur (`server`)**, 4 modules : `auth` (**OIDC seulement**, découverte CLI **RFC 9728** `/.well-known/oauth-protected-resource`, aucun mode `dev` sans vérification dans le binaire ; faux IdP OIDC local [`tests/idp/`](../../tests/idp/README.md)), `upstream` (**`WorkspaceResolver`**), `core` (2 passes épinglées `@<H>` + contrôle push) et **`JoshPool`** (`josh-proxy` durci sur `127.0.0.1` par `workspace_id`). Schémas détaillés : [`docs/architecture-serveur.html`](architecture-serveur.html).
- **1 image Docker générique open source ([`#12`](https://github.com/eltonio450/git-acl/issues/12)) :** `StaticWorkspaceResolver` + `JoshPool` avec **`JOSH_POOL_MAX_WORKERS=1`**, zéro PostgreSQL, configurable par variables d'environnement.
- **2 pipelines de spécialisation par digest :**
  - **Offre propriétaire managée Clerk → 1 service Railway ([`#13`](https://github.com/eltonio450/git-acl/issues/13)) :** `ClerkDbWorkspaceResolver` (Postgres + GitHub App tokens RAM) + `JoshPool` (**`JOSH_POOL_MAX_WORKERS=N`**) sur volume `/cache/josh/<ws_id>` (process idle tué à 0 Mo RAM, dossier conservé chaud sur disque, éviction LRU > 80 %).
  - **Déploiement Google Workspace OIDC ([`#14`](https://github.com/eltonio450/git-acl/issues/14)) :** même image générique `#12` (`StaticWorkspaceResolver` + `JOSH_POOL_MAX_WORKERS=1`, zéro DB), déployable sur Cloud Run ou Railway.
- **Suivi actif sur les issues GitHub ([`eltonio450/git-acl`](https://github.com/eltonio450/git-acl/issues)) :**
  - `stream:auth` : [`#3`](https://github.com/eltonio450/git-acl/issues/3) (protocole OIDC & RFC 9728) · [`#4`](https://github.com/eltonio450/git-acl/issues/4) (`OidcAuthenticator` + `tests/idp`) · [`#5`](https://github.com/eltonio450/git-acl/issues/5) (profils Clerk & Google)
  - `stream:cli` : [`#6`](https://github.com/eltonio450/git-acl/issues/6) (socle CLI multi-serveurs & credential helper) · [`#7`](https://github.com/eltonio450/git-acl/issues/7) (PKCE & Device Flow)
  - `stream:e2e-core` : [`#8`](https://github.com/eltonio450/git-acl/issues/8) (lecture durcie 2 passes) · [`#9`](https://github.com/eltonio450/git-acl/issues/9) (push contrôlé épinglé) · [`#10`](https://github.com/eltonio450/git-acl/issues/10) (`:rev`/`no-splice` & déplacements) · [`#15`](https://github.com/eltonio450/git-acl/issues/15) (`WorkspaceResolver` & `JoshPool`)
  - `stream:web` : [`#11`](https://github.com/eltonio450/git-acl/issues/11) (site web GitFacet & portail version managée)
  - `stream:deploy` : [`#12`](https://github.com/eltonio450/git-acl/issues/12) (image Docker générique GHCR) · [`#13`](https://github.com/eltonio450/git-acl/issues/13) (pipeline Clerk → Railway) · [`#14`](https://github.com/eltonio450/git-acl/issues/14) (pipeline Google OIDC)
- **Premier périmètre :** `skills` (fichiers texte légers, seuils visés dans le tableau de la Phase 0) ; **écriture directe sur `main` en Phase 1**, **Change Requests / PRs en Phase 2**.

*(État de `server/` au 9/12/2026 : la lecture en deux passes sur la même tête épinglée, l'annonce de `main` seule, le refus fail-closed `503` et le durcissement `josh-proxy` sont implémentés en `0e58363` / `dae03e7` ; restent l'auth OIDC, `WorkspaceResolver`/`JoshPool`, le push contrôlé et la coupure temporelle.)*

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

Ces valeurs sont des hypothèses de performance à mesurer, pas des limites imposées aux utilisateurs : les seules limites imposées sont celles de GitHub (fichier de plus de 100 Mio et push de plus de 2 Gio refusés ; 1 Mio = 1 048 576 octets, 1 Gio = 1 024 Mio), décision D26 de [`openspec/changes/mvp-phase-1/design.md`](../../openspec/changes/mvp-phase-1/design.md).

**Critère Go / No-Go :** tests 1–3 verts et seuils du tableau ci-dessus atteints.

---

## Phase 1 — MVP Open Source & Offre Managée (`stream:*`, `#3`–`#15`)

- [ ] **Image Docker générique (`#12`) & pipelines de déploiement (`#13` Clerk/Railway, `#14` Google OIDC) :** `server` (Rust) + `josh-proxy` durci supervisé par `JoshPool` (`JOSH_POOL_MAX_WORKERS=1` en open source, `N` sur 1 service Railway multi-tenant).
- [ ] **Authentification OIDC seulement (`#3`–`#5`) & CLI (`#6`–`#7`) :** `OidcAuthenticator` (OIDC Discovery + JWKS + claim mapping déclaratif + presets `clerk`, `google`, `generic`), découverte CLI RFC 9728 (`GET /.well-known/oauth-protected-resource`), PKCE / Device Flow et `git credential helper` scopé par URL. Aucun fournisseur `dev` sans vérification dans le binaire : faux IdP OIDC local (`tests/idp/`) pour le dev et les bancs E2E.
- [ ] **`WorkspaceResolver` & `JoshPool` (`#15`) :** trait `WorkspaceResolver` (`StaticWorkspaceResolver` vs `ClerkDbWorkspaceResolver`), isolation disque/RAM par `workspace_id`, arrêt idle à 0 Mo RAM, éviction LRU disque (> 80 %) et `repack --cruft` verrouillé par workspace.
- [ ] **Compilateur `.org/` + `**/.permissions` & lecture sécurisée (`#8`, `#10`) :**
  - Deux passes sur la même tête épinglée `@<H>`, cache ACL indexé par `(workspace_id, H)`, fail-closed `503`.
  - Calcul `birth_commit(u, path)` → filtre `josh` (`:rev` + `no-splice` + masquage des déplacements D28).
- [ ] **Moteur `pre-receive` (`#9`) :**
  - Contrôles `read` / `write` / `admin`, protection des sous-dossiers cachés `inherit: false` et de `.org/`, refus unique `non-autorise`, garde frontière lecteurs + renommages exacts D29, seuils GitHub (100 Mio / 2 Gio), transmission par adresse épinglée `@<H>`.
- [ ] **Site web produit GitFacet (`#11`) :** landing, documentation CLI/self-hosting et point d'entrée vers la version managée Clerk/Railway (séparé du binaire `server`).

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
