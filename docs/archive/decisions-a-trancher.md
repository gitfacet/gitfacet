> **Document archivé le 9 décembre 2026 — ne fait plus foi.** Chaque point est tranché ou suivi dans [`docs/adr/`](../adr/README.md) ; correspondance point par point dans [ADR-006](../adr/ADR-006-revue-pr1.md). Index : [`docs/archive/README.md`](README.md).

# Décisions à trancher — sync Antoine × Étienne (9 décembre 2026)

Revue de la PR #1 (`d4a3976`) avant de démarrer l'implémentation Phase 0 / Phase 1. Chaque point résume le constat vérifié dans le dépôt, les options et la recommandation par défaut.

Les recommandations ci-dessous sont reprises comme proposition dans `openspec/changes/mvp-phase-1/`, à valider.

---

## P0 — Sécurité & sémantique `.permissions`

### 1. Garder `files:` dès le MVP, et corriger les failles `admin` dossier vs `admin` fichier
- **Constats :**
  - **Faille de suppression ([`docs/permissions-spec.md` §4 n°1](permissions-spec.md)) :** la règle autorise un `admin` de dossier à supprimer `.permissions`. Si un `admin` de `rh/` (qui n'a pas accès à `grille-salaires.md`, en `inherit: false`) supprime `rh/.permissions`, `grille-salaires.md` hérite soudainement de `/` (`@all: read`) → **fuite à toute l'entreprise**.
  - **Contradiction & impasse UX :** un `admin` d'un fichier partagé seul (`charte-teletravail.md`) est censé pouvoir éditer `files.<nom>`, mais il **ne voit pas `rh/.permissions`** dans son clone. En parallèle, le tableau des rôles dit qu'un `admin` de dossier édite *« tout le `.permissions` »*, ce qui contredit la règle de diff sémantique (`admin` du fichier requis pour `files.<nom>`).
  - **Coût MVP :** `files:` impose un diff sémantique YAML, des conflits Git sur `.permissions`, des faux positifs « entrée orpheline » lors d'une validation locale chez les utilisateurs sans accès, et multiplie les clauses `:rev()`/`:exclude[::fichier]` dans `josh-core`.
- **Options :**
  - [ ] **Option A (Recommandée MVP) :** démarrer le MVP Phase 1 en **granularité dossier uniquement** (un sous-dossier `rh/private/` en `inherit: false` cache en plus jusqu'au *nom* du fichier), et reporter `files:` en Phase 2.
  - [ ] **Option B :** garder `files:` dès le MVP en corrigeant la spec : (1) interdire la suppression de `.permissions` s'il contient une entrée `files.<nom>` dont le pusher n'est pas `admin`, (2) réserver l'édition de `files.<nom>` aux `admin` du dossier (ou uniquement via l'UI Web pour un `admin` fichier seul), (3) retirer le contrôle « entrée orpheline » de la validation locale (côté serveur uniquement).
- **Décision :** _à trancher_

---

### 2. Comportement de `push_mode: pr` en Phase 1 (fail-closed vs ignoré)
- **Constat :** [`docs/permissions-spec.md`](permissions-spec.md) indique qu'en Phase 1 `push_mode: pr` est validé mais **silencieusement ignoré** (tout passe direct sur `main`), alors que `brain/` place déjà `push_mode: pr` dans 4 fichiers (`admins.yaml`, `company-brain/`, `dev/`, `rh/`). Un admin peut croire protéger un fichier alors que n'importe quel `write` pousse direct sur `main`.
- **Options :**
  - [ ] **Option A (Recommandée) :** en Phase 1, **fail-closed** — le proxy rejette `push_mode: pr` (ou on le retire des fixtures Phase 1 jusqu'à l'activation des Change Requests en Phase 2).
  - [ ] **Option B :** accepter `push_mode: pr` avec un avertissement explicite au `git push` tant que la Phase 2 n'est pas livrée.
- **Décision :** _à trancher_

---

### 3. `inherit: false` doit-il aussi réinitialiser `history_on_grant` (et `push_mode`) ?
- **Constat :** dans l'algorithme actuel ([`docs/permissions-spec.md`](permissions-spec.md)), `inherit: false` remet les **rôles** à zéro, mais **`history_on_grant` et `push_mode` continuent d'hériter du parent**. Si `/` est en `history_on_grant: full` (code) et `rh/` pose `inherit: false` sans repréciser `history_on_grant`, `rh/` expose silencieusement tout son historique passé lors d'un partage.
- **Options :**
  - [ ] **Option A (Recommandée) :** `inherit: false` réinitialise **aussi** `history_on_grant` au défaut sûr (`none`) ; `push_mode` reste hérité ou passe au défaut explicite.
  - [ ] **Option B :** garder l'héritage séparé, mais rendre `history_on_grant` obligatoire dès que `inherit: false`.
- **Décision :** _à trancher_

---

### 4. Auto-exclusion : autoriser les dossiers/fichiers « super-admins only » ?
- **Constat :** la règle n° 4 ([`docs/permissions-spec.md`](permissions-spec.md)) interdit une entrée `files.<nom>` en `inherit: false` sans aucun `admin` local (hors super-admins), mais ne l'applique pas aux dossiers — et bloque le cas légitime d'un document en `read` pour `@all` administré uniquement par `.org/admins.yaml`.
- **Options :**
  - [ ] **Option A (Recommandée) :** autoriser 0 `admin` local tant que `.org/admins.yaml` reste non vide (les super-admins ne peuvent jamais être exclus), avec la même règle pour dossiers et fichiers.
  - [ ] **Option B :** exiger au moins 1 `admin` local partout (dossiers ET fichiers en `inherit: false`).
- **Décision :** _à trancher_

---

### 5. Format des identités utilisateurs (`login` vs emails / externes)
- **Constat :** [`docs/permissions.schema.json`](permissions-v2.schema.json) impose `^@?[A-Za-z0-9][A-Za-z0-9._-]*$`, ce qui interdit les adresses email (`alice@externe.com`). Tant qu'on reste strictement mono-domaine Google Workspace (`ORG_DOMAIN`), le préfixe `alice` marche, mais inviter un externe/prestataire ou un second domaine casserait la syntaxe (collision avec `@groupe`).
- **Options :**
  - [ ] **Option A (Recommandée pour garder le futur ouvert) :** séparer explicitement `groups:` et `users:` (ou préfixer `group:rh` / `user:alice@acme.com`), pour supporter nativement les emails dès le jour 1.
  - [ ] **Option B :** assumer `login` mono-domaine (`ORG_DOMAIN`) en v1/v2 et faire un `version: 3` le jour où les externes arrivent.
- **Élément versé au dossier (échange d'architecture du 9/12/2026, sans trancher) :** un outil open source qui ne gère que la connexion unique d'entreprise (SSO, *single sign-on* : une seule connexion, celle de l'entreprise, ouvre tous les outils) prend comme identifiant de membre l'identifiant que lui donne cette connexion unique. L'identité devenant une brique interchangeable, la forme de l'identifiant rendu dépendra du fournisseur (`design.md` du MVP, D31).
- **Décision :** _à trancher_

---

## P0 — Architecture & déploiement

### 6. Front-end `web/` : 1 seul Docker serverless vs 2 services (Next.js sur Vercel + Proxy Rust)
- **Constat :** on avait convergé vers **1 seul Docker serverless** (Cloud Run / Fly, 5 env vars, facile à self-hoster). La PR #1 ajoute `web/` en **Next.js SSR** (sans `output: "export"`) déjà déployé sur une **URL publique Vercel** (`git-acl-web.vercel.app`).
- **Risques si 2 services :** self-hosting plus lourd (2 conteneurs), partage de session OAuth / cookies / CORS entre Vercel et Cloud Run, et exposition publique d'un projet privé.
- **Options :**
  - [ ] **Option A (Recommandée) :** garder **1 seul Docker serverless** — passer `web/` en export statique (`output: "export"` ou Vite/React statique) servi directement par le binaire Rust (`axum`), et retirer/protéger le déploiement Vercel public.
  - [ ] **Option B :** assumer explicitement **2 services** (Next.js sur Vercel + Proxy Rust sur Cloud Run), mettre à jour `README.md` / `docs/architecture.md` en conséquence, et protéger le déploiement Vercel par auth.
- **Décision :** _à trancher_

---

## P1 — Hygiène du dépôt & priorité immédiate

### 7. Nettoyer les doublons (`brain/` vs `examples/company-repo/`, `site/index.html` vs `web/`)
- **Constats :**
  - Deux arborescences d'exemple cohabitent (`examples/company-repo/` en EN v1 vs `brain/` en FR v2, où `antoine` manque dans `brain/.org/admins.yaml`).
  - Deux sites cohabitent (`site/index.html` autonome non synchronisé avec v2 vs `web/` placeholder Next.js).
- **Options :**
  - [ ] **Option A (Recommandée) :** garder **`brain/` comme unique fixture officielle** (y ajouter `antoine` dans `brain/.org/admins.yaml` et supprimer `examples/company-repo/`), et trancher si `site/index.html` est intégré dans `web/` ou reste la doc statique d'architecture.
  - [ ] **Option B :** garder `examples/company-repo/` séparé de la fixture de test `brain/`.
- **Décision :** _à trancher_

---

### 8. Go immédiat sur le PoC technique Phase 0 (`josh-core` + cold start)
- **Constat (mis à jour le 8 décembre 2026) :** au moment de la revue, le dépôt n'avait **aucune ligne de test `josh-core`**. Depuis, le banc `tests/phase0/` existe (22 scénarios sur un vrai josh-proxy, commande `tests/run.sh`) ; résultats détaillés dans la section Phase 0 de [`roadmap.md`](roadmap.md). Les trois risques de départ :
  1. Le roundtrip `git push` (`unapply`) à travers `:rev` + `no-splice` (et `:exclude[::fichier]` si `files:` est retenu) : **vérifié**, avec une syntaxe de filtre différente de celle prévue (scénarios 05, 06, 07).
  2. Le temps de cold start réel sur Cloud Run / Fly sans cache externe (repo de test 50–200 Mo) : **mesuré seulement en local**, reste à faire sur Cloud Run ou Fly.
  3. Le volume réseau réel d'un `git fetch` post-révocation : **vérifié**, quelques centaines d'octets (scénario 08) pour un petit dépôt et une période d'accès récente. Exception mesurée par le scénario 22 : quand le dossier retiré était lisible depuis le début de l'historique, aucun commit n'est commun avec l'ancienne copie, qui retélécharge presque toute sa vue, autant qu'un clone neuf (43 Mio, soit environ 45 Mo, sur un dépôt de 47 Mio, soit environ 50 Mo ; 1 Mio = 1 048 576 octets). Le clone partiel `--filter=blob:none` n'est pas pris en charge par josh (scénario 12).
- **Action proposée :**
  - [ ] Geler les ajouts de spec/UI tant que les **3 tests Phase 0** ne sont pas validés par un petit repo/script exécutable sur `brain/`.
- **Décision :** _à trancher_
