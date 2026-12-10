# Spécification des scénarios E2E — Module `core` (`git-acl` serveur)

Ce document explicite **un par un** tous les scénarios end-to-end que le module serveur (`server/` + `josh-proxy`) doit valider en CI, du plus simple au plus complexe, afin qu'on puisse les relire, les arbitrer ensemble et les automatiser.

---

## 1. Architecture du banc E2E (`core`)

Le banc teste le serveur complet en **boîte noire Git** sans aucune dépendance externe (**sans OIDC** et **sans GitHub**) :

```text
┌───────────────────────────┐
│   Client git (scénario)   │  Authorization: Basic <user>:<user>
└─────────────┬─────────────┘
              │ HTTP Git Smart Protocol
              ▼
┌───────────────────────────┐
│ Module Auth (mode `dev`)  │  IDENTITY_PROVIDER=dev : renvoie directement <user>
├───────────────────────────┤
│ Module Core (`server/`)   │  git-acl-gateway (crates/acl + crates/gateway)
└─────────────┬─────────────┘
              │ URL épinglée @<HEAD><filtre>.git
              ▼
┌───────────────────────────┐
│    josh-proxy (durci)     │  uploadpack.allow*SHA1InWant = false
└─────────────┬─────────────┘
              │ HTTP + jeton de service local
              ▼
┌───────────────────────────┐
│  Upstream Git (conteneur) │  Dépôt local (lighttpd + git http-backend)
└───────────────────────────┘
```

> **Séparation des environnements :**
> - **Banc E2E CI (`core`) :** `IDENTITY_PROVIDER=dev` (utilisateur passé directement par le test, zéro OIDC) + dépôt Git local en conteneur.
> - **Déploiement Railway :** même image Docker générique (distribuée en privé), lancée en `IDENTITY_PROVIDER=oidc` avec l'application OIDC réelle (`OIDC_ISSUER`, `OIDC_AUDIENCES`, `OIDC_CLI_CLIENT_ID`, etc.) devant le vrai dépôt amont.

### Double oracle systématique sur chaque scénario

Chaque scénario vérifie **les deux côtés** :

1. **Côté client (`git`)** :
   - Code retour (`0` si accepté, non nul si refusé).
   - En cas de refus : code HTTP (`401` / `403` / `404` / `503`) ou ligne `remote: git-acl: refusé : <chemin> : <code> : <explication>` ; **aucune fuite** de nom de chemin, fichier, dossier ou groupe caché.
   - Après un `clone`/`fetch` : liste exacte des fichiers présents/absents + vérification que `git rev-list --all --objects` et `git log --all` ne contiennent aucun objet, nom ou contenu interdit.
   - Après un `push` accepté : `git fetch` ne montre **aucune divergence** (`HEAD == origin/main`).
2. **Côté dépôt amont local (`upstream`)** :
   - En cas de refus : `HEAD` strictement inchangé, 0 commit ajouté, 0 branche créée.
   - En cas d'acceptation : `HEAD` avancé exactement des commits attendus, **seule branche `main`**, **historique linéaire** (0 commit de fusion), contenu exact des fichiers créés/modifiés/supprimés.
   - Dans **tous** les cas : les `tree` hashes (`git rev-parse main:<dossier>`) de tous les dossiers cachés ou non concernés restent **strictement inchangés**.

---

## 2. Jeu de données de référence

Tous les scénarios partent de ce dépôt initial unique, réinitialisé proprement entre les scénarios qui écrivent.

### 2.1 Utilisateurs et groupes

**Super-admins (`admin: true` in `.org/users.yaml`) :** `antoine`, `etienne`. Every name below is declared in `.org/users.yaml` (`sub: user_<name>`, as issued by the test IdP); `zoe` is not.

**`@all` (intégré) :** désigne automatiquement **tout utilisateur authentifié** (aucun fichier `.org/groups/all.yaml` ; ce nom de fichier est réservé et refusé).

**Groupes (`.org/groups/<nom>.yaml`) :**

| Groupe | Membres |
|---|---|
| `@dev` | `alice`, `bob`, `prestataire` |
| `@rh` | `carole`, `claire` |
| `@rh-directors` | `carole` |
| `@managers` | `alice`, `julien` |

**Profils des utilisateurs testés :**

| Utilisateur | Super-admin | Groupes | Profil / intérêt du test |
|---|---|---|---|
| `antoine` | **Oui** | *(aucun nécessaire)* | Super-admin global, non cité dans les `.permissions` |
| `alice` | Non | `@dev`, `@managers` | Multi-groupes + `admin` local (`dev/`, `users/alice/`) |
| `bob` | Non | `@dev` | Membre `write` par groupe + `admin` perso (`users/bob/`) + cas `read` plus profond sur `dev/archives/` |
| `carole` | Non | `@rh`, `@rh-directors` | `admin` sur `rh/` et sur les dossiers fermés RH (`rh/direction/`, `rh/archives/confidentiel/`) |
| `claire` | Non | `@rh` | **`write` sur un parent (`rh/`, `rh/archives/`) qui contient des sous-dossiers cachés** (scénarios critiques de collision & suppression) |
| `julien` | Non | `@managers` | `read` via `@all` + accès au sous-dossier ré-ouvert `rh/direction/annonce-publique/` et `juridique/`, 0 écriture |
| `zoe` | Non | **Aucun groupe** | Utilisateur authentifié sans groupe : vérifie que `@all` intégré donne `read` partout où `@all` s'applique, 0 écriture |
| `prestataire` | Non | `@dev` | Utilisé sur la **variante sans `@all`** (`L08`, `A05`) : accès limité à `company-brain/` et `dev/` |
| `fantome` | Non | **Aucun groupe** | Utilisé sur la **variante sans `@all`** (`L03`) : authentifié mais aucun droit → vue vide (`403`) |

### 2.2 Arborescence et règles `.permissions` (granularité dossier uniquement)

| Chemin | `inherit` | `grants` | Fichiers initiaux | Rôle dans la matrice |
|---|---|---|---|---|
| `/` (`.permissions`) | `true` | `@all: read` | `README.md` | Racine lisible par tout utilisateur authentifié (`@all`), écriture super-admin seule |
| `.org/` | *(règle fixe)* | *(hors `.permissions`)* | `users.yaml`, `groups/*.yaml` | Lecture si l'utilisateur a accès à `/` (ou au dépôt), écriture super-admins uniquement |
| `company-brain/` | `true` | `@dev: write` | `SKILL.md` | Hérite `@all: read`, ajoute `@dev: write` |
| `dev/` | `true` | `@dev: write`, `alice: admin` | `choix-tech.md`, `notes.md` | Dossier équipe avec `admin` local + `write` groupe |
| `dev/sous-dossier/` | *(absent)* | *(hérite de `dev/`)* | `guide.md` | Héritage simple sans `.permissions` |
| `dev/archives/` | `true` | `bob: read` | `2025.md` | Vérifie qu'un `read` plus profond **ne retire pas** un `write` hérité (`max`) |
| `rh/` | `true` | `@all: read`, `@rh: write`, `@rh-directors: admin` | `politique-rh.md`, `note-interne.md` | Cumul de plusieurs règles au même niveau (`max`) |
| `rh/direction/` | **`false`** | `@rh-directors: admin` | `grille-salaires.md` | **Coupure d'héritage** : caché à `claire` pourtant `write` sur `rh/` |
| `rh/direction/annonce-publique/` | **`false`** | `@managers: read`, `@rh-directors: admin` | `communique.md` | **Ré-inclusion imbriquée** : visible par `@managers` dans un dossier parent caché |
| `rh/archives/` | *(absent)* | *(hérite de `rh/`)* | `2025.md` | Dossier inscriptible par `claire` contenant un sous-dossier caché |
| `rh/archives/confidentiel/` | **`false`** | `@rh-directors: admin` | `audit.md` | Sous-dossier caché à l'intérieur de `rh/archives/` |
| `users/alice/` | **`false`** | `alice: admin` | `notes.md` | Espace personnel privé d'`alice` |
| `users/bob/` | **`false`** | `bob: admin` | `notes.md` | Espace personnel privé de `bob` |
| `juridique/` | **`false`** | `@managers: read` | `statuts.md` | Dossier fermé avec **0 admin local** (administré uniquement par les super-admins) |

### 2.3 Matrice des rôles effectifs (`Utilisateur × Chemin`, jeu principal)

Légende : `-` = `aucun` (invisible), `R` = `read`, `W` = `write`, `A` = `admin`.

| Utilisateur | `/` | `.org/` | `company-brain/` | `dev/` & `dev/sous-dossier/` | `dev/archives/` | `rh/` & `rh/archives/` | `rh/direction/` | `rh/direction/annonce-publique/` | `rh/archives/confidentiel/` | `users/alice/` | `users/bob/` | `juridique/` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `antoine` | **A** | **A** | **A** | **A** | **A** | **A** | **A** | **A** | **A** | **A** | **A** | **A** |
| `alice` | R | R | **W** | **A** | **A** | R | - | R | - | **A** | - | R |
| `bob` | R | R | **W** | **W** | **W** | R | - | - | - | - | **A** | - |
| `carole` | R | R | R | R | R | **A** | **A** | **A** | **A** | - | - | - |
| `claire` | R | R | R | R | R | **W** | - | - | - | - | - | - |
| `julien` | R | R | R | R | R | R | - | R | - | - | - | R |
| `zoe` | R | R | R | R | R | R | - | - | - | - | - | - |

> **Variante sans `@all`** : `/.permissions` avec `grants: {}` **et** `rh/.permissions` sans la ligne `"@all": read`, utilisée uniquement par `L03`, `L08`, `A05` (`reset_depot sans-all`). Droits attendus, calculés avec ces deux fichiers :
> - `prestataire` (`@dev`) : `W` sur `company-brain/`, `dev/`, `dev/sous-dossier/`, `dev/archives/` ; `-` partout ailleurs (y compris `/`, `.org/`, `rh/` et `rh/archives/`, `users/`, `juridique/`).
> - `fantome` (aucun groupe) : `-` partout → **HTTP `403`** (vue vide).

---

## 3. Catalogue des scénarios (du plus simple au plus complexe)

Statut de suivi :
- `[ ]` à valider ensemble puis implémenter / brancher en CI
- `[~]` partiellement couvert dans les bancs existants (`tests/e2e/scenarios/` ou `proxy-cases/`), à aligner sur le banc `core`

---

### Bloc 0 — Authentification directe (`dev`) et lecture / visibilité (`L01`–`L14`)

Prérequis : avant toute écriture, chaque utilisateur ne doit recevoir que sa vue exacte.

| ID | Statut | Acteur | Action | Résultat attendu (Client + Amont) |
|---|---|---|---|---|
| **L01** | `[~]` | *(anonyme)* | `git ls-remote` sans en-tête `Authorization` | **HTTP `401`** avec `WWW-Authenticate: Basic` ; aucun objet reçu. |
| **L02** | `[~]` | `""`, `Alice`, `élodie`, `../bad` | `git ls-remote` avec identifiant invalide en mode `dev` | **HTTP `401`** ; aucun objet reçu. |
| **L03** | `[~]` | `fantome` *(variante sans `@all`)* | `git clone` | **HTTP `403`** (`aucun accès` / vue vide) ; aucun dépôt vide servi, `.org/` non exposé. |
| **L04** | `[~]` | `antoine` | `git clone` | **OK** : tous les fichiers présents, `HEAD` identique à celui de l'amont. |
| **L05** | `[ ]` | `alice` | `git clone` | **OK** : voit `README.md`, `.org/`, `company-brain/`, `dev/**`, `rh/politique-rh.md`, `rh/archives/2025.md`, `rh/direction/annonce-publique/communique.md`, `users/alice/notes.md`, `juridique/statuts.md`. **Absents** (arbre + objets + log) : `rh/direction/grille-salaires.md`, `rh/direction/.permissions`, `rh/archives/confidentiel/**`, `users/bob/**`. |
| **L06** | `[~]` | `claire` | `git clone` | **OK** : voit `rh/**` sauf `rh/direction/**` et `rh/archives/confidentiel/**` ; aucun objet ni nom caché dans `git rev-list --all --objects`. |
| **L07** | `[~]` | `carole` | `git clone` | **OK** : voit tout `rh/**` (dont `rh/direction/grille-salaires.md` et `rh/archives/confidentiel/audit.md`). **Absents** : `users/alice/**`, `users/bob/**`, `juridique/**`. |
| **L08** | `[~]` | `prestataire` *(variante sans `@all`)* | `git clone` | **OK** : voit uniquement `company-brain/**` et `dev/**`. **Absents** : `README.md`, `.org/**`, `rh/**`, `users/**`, `juridique/**`. |
| **L09** | `[ ]` | `zoe` *(aucun groupe, `@all` intégré)* | `git clone` | **OK** : voit `/` et tous les dossiers ouverts par `@all` sans être listée dans aucun fichier de groupe ; aucun dossier fermé (`rh/direction/**`, `rh/archives/confidentiel/**`, `users/**`, `juridique/**`). |
| **L10** | `[ ]` | `claire`, `carole`, `bob` | Inspection des `.permissions` après `clone` | Chaque utilisateur voit les `.permissions` des seuls dossiers où il a au moins `read` (`claire` voit `rh/.permissions`, jamais `rh/direction/.permissions` ; `bob` voit `users/bob/.permissions`, jamais `users/alice/.permissions`). |
| **L11** | `[~]` | `bob` | `git fetch origin <sha_blob_grille_salaires>` et `<sha_commit_amont>` | **Refusé** (`not our ref` / `unadvertised object`), 0 objet caché reçu (vérifie le durcissement de `josh-proxy`). |
| **L12** | `[~]` | `antoine`, `bob` | `git ls-remote` alors que l'amont a aussi une branche `brouillon` et un tag `v1` | Sortie contenant **exactement** `HEAD` (→ `refs/heads/main`) et `refs/heads/main` ; `git fetch origin brouillon` échoue. |
| **L13** | `[~]` | `alice` | Requête vers `…/depot.git:/.git`, `…/depot.git@<sha>.git`, `…/autre.git`, `…/depot.git/info/lfs/objects` | **HTTP `404`** après authentification. |
| **L14** | `[~]` | `antoine`, `bob` | Un `.permissions` invalide existe à la tête de l'amont (injecté directement dans l'amont), puis est corrigé | Pendant l'invalidité : **HTTP `503`** pour tous (même super-admin) et `GET /ready` = **`503`**. Après correction : reprise automatique sans redémarrage. |

---

### Bloc 1 — Actions simples : AJOUTER un fichier (`A01`–`A16`)

Point de départ de notre revue : chaque utilisateur clone, crée un **nouveau fichier** (absent de l'amont), commit et lance `git push origin main`.

| ID | Statut | Acteur | Appartenance / rôle sur la cible | Action exacte (fichier créé) | Attendu côté client | Attendu côté amont |
|---|---|---|---|---|---|---|
| **A01** | `[ ]` | `bob` | `@dev` → `write` sur `dev/` | Crée `dev/nouveau.md` + push | **Accepté** (`rc=0`) ; `git fetch` sans divergence | `HEAD` +1 commit linéaire ; `dev/nouveau.md` créé ; arbres cachés inchangés |
| **A02** | `[ ]` | `bob` | Hérite `write` de `dev/` | Crée `dev/sous-dossier/tuto.md` + push | **Accepté** | `HEAD` +1 ; `dev/sous-dossier/tuto.md` présent |
| **A03** | `[ ]` | `bob` | Hérite `write` de `dev/` sur un sous-dossier inexistant | Crée `dev/sprint-1/plan.md` + push | **Accepté** | `HEAD` +1 ; `dev/sprint-1/plan.md` présent |
| **A04** | `[ ]` | `bob` | `dev/` donne `write`, `dev/archives/` donne `bob: read` (`inherit: true`) → rôle effectif = `max = write` | Crée `dev/archives/2026.md` + push | **Accepté** | `HEAD` +1 ; `dev/archives/2026.md` présent |
| **A05** | `[ ]` | `prestataire` *(variante sans `@all`)* | `@dev` seul → `write` sur `company-brain/`, aucun accès sur `/` ni `rh/` | Crée `company-brain/guide.md` + push | **Accepté** | `HEAD` +1 ; `company-brain/guide.md` présent ; `README.md` et `rh/` inchangés |
| **A06** | `[ ]` | `alice` puis `carole` | `admin` local (`dev/` pour `alice`, `rh/direction/` pour `carole`) | `alice` crée `dev/adr.md` ; `carole` crée `rh/direction/budget.md` | **Acceptés** tous les deux | `HEAD` +2 ; fichiers présents aux bons chemins |
| **A07** | `[ ]` | `alice` | `admin` de son espace perso (`users/alice/`, `inherit: false`) | Crée `users/alice/todo.md` + push | **Accepté** ; puis `bob` fait `git fetch` et ne voit rien (0 objet de `todo.md`) | `HEAD` +1 ; `users/alice/todo.md` présent ; `users/bob/` inchangé |
| **A08** | `[ ]` | `antoine` | Super-admin sur dossier `inherit: false` sans admin local (`juridique/`) | Crée `juridique/annexe.md` + push | **Accepté** | `HEAD` +1 ; `juridique/annexe.md` présent |
| **A09** | `[ ]` | `alice` et `zoe` | `read` uniquement sur la racine `/` (via `@all`) | Créent `note-racine.md` + push | **Refusé** : `note-racine.md : non-autorise : écriture non autorisée sur ce chemin` | `HEAD` inchangé |
| **A10** | `[ ]` | `bob`, `julien`, `zoe` | `read` uniquement sur le dossier cible | `bob` crée `rh/intrus.md` ; `julien` crée `dev/intrus.md` ; `zoe` crée `company-brain/intrus.md` | **Refusés** : `non-autorise` | `HEAD` inchangé |
| **A11** | `[ ]` | `bob` | `read` sur `rh/`, sous-dossier inexistant | Crée `rh/nimportequoi/x.md` + push | **Refusé** : `rh/nimportequoi/x.md : non-autorise : écriture non autorisée sur ce chemin` | `HEAD` inchangé |
| **A12** | `[ ]` | `bob` puis `alice` | `aucun` (dossier caché existant) | `bob` crée `rh/direction/x.md` ; `alice` crée `users/bob/x.md` | **Refusés** avec **exactement le même code et message** que `A11` (`non-autorise`), sans jamais indiquer si le dossier existe | `HEAD` inchangé ; `rh/direction/` et `users/bob/` inchangés |
| **A13** | `[ ]` | `claire` | `write` sur le parent `rh/`, mais **`aucun`** sur `rh/direction/` (`inherit: false`) | Crée `rh/direction/x.md` + push | **Refusé** : `rh/direction/x.md : non-autorise : écriture non autorisée sur ce chemin` | `HEAD` inchangé ; `rh/direction/` inchangé |
| **A14** | `[ ]` | `bob` vs `alice` | `bob` = `write` sur `dev/` ; `alice` = `admin` sur `dev/` | Créent `dev/secret/.permissions` (`inherit: false`, `grants: { alice: admin }`) + push | `bob` : **Refusé (`non-autorise`)** ; `alice` : **Accepté** | Avec `bob` : inchangé ; avec `alice` : `dev/secret/.permissions` présent et appliqué dès la requête suivante |
| **A15** | `[ ]` | `carole` vs `antoine` | Création de groupe dans `.org/groups/` | (a) `carole` crée `.org/groups/ops.yaml` ; (b) `antoine` crée `.org/groups/ops.yaml` ; (c) `antoine` crée `.org/groups/all.yaml` (nom réservé) | (a) **Refusé (`non-autorise`)** ; (b) **Accepté** ; (c) **Refusé (`format`, `@all` est intégré)** | Seul (b) ajoute `.org/groups/ops.yaml` |
| **A16** | `[ ]` | `carole` + `claire` | Isolation après ajout dans un dossier fermé | `carole` ajoute `rh/direction/secret-2026.md` + push ; `claire` lance `git fetch` puis un clone neuf | `carole` : `git fetch` sans divergence ; `claire` : ni le fichier ni le commit ni son message n'apparaissent | `HEAD` +1 ; `rh/direction/secret-2026.md` présent |

---

### Bloc 2 — Actions simples : SUPPRIMER un fichier (`S01`–`S11`)

Chaque utilisateur clone, supprime un fichier (`git rm`) ou un dossier, commit et lance `git push origin main`.

| ID | Statut | Acteur | Appartenance / rôle sur la cible | Action exacte | Attendu côté client | Attendu côté amont |
|---|---|---|---|---|---|---|
| **S01** | `[ ]` | `bob` | `write` sur `dev/` | `git rm dev/notes.md` + push | **Accepté** ; `git fetch` sans divergence | `HEAD` +1 ; `dev/notes.md` absent de `main` ; autres fichiers intacts |
| **S02** | `[ ]` | `bob` | Hérite `write` sur `dev/sous-dossier/` | `git rm dev/sous-dossier/guide.md` + push | **Accepté** | `HEAD` +1 ; `dev/sous-dossier/guide.md` absent |
| **S03** | `[ ]` | `alice` | `admin` sur `users/alice/` | `git rm users/alice/notes.md` + push | **Accepté** | `HEAD` +1 ; `users/alice/notes.md` absent ; `users/bob/` inchangé |
| **S04** | `[ ]` | `carole` | `admin` sur `rh/direction/` | `git rm rh/direction/grille-salaires.md` + push | **Accepté** | `HEAD` +1 ; fichier absent de `main` |
| **S05** | `[ ]` | `julien`, `bob`, `zoe` | `read` uniquement sur la cible | `julien` / `bob` : `git rm rh/politique-rh.md` ; `zoe` : `git rm README.md` + push | **Refusés** : `non-autorise` | `HEAD` inchangé ; fichiers toujours présents |
| **S06** | `[ ]` | `alice` | `read` sur sous-dossier ré-ouvert `rh/direction/annonce-publique/` | `git rm rh/direction/annonce-publique/communique.md` + push | **Refusé** : `non-autorise` | `HEAD` inchangé |
| **S07** | `[ ]` | `claire` | `write` sur `rh/archives/`, **`aucun`** sur le sous-dossier caché `rh/archives/confidentiel/` | `git rm -r rh/archives` + push *(supprime tout ce qu'elle voit sous `rh/archives/`)* | **Accepté** | `HEAD` +1 ; `rh/archives/2025.md` supprimé ; **`rh/archives/confidentiel/audit.md` et `rh/archives/confidentiel/.permissions` strictement intacts** |
| **S08** | `[ ]` | `bob` vs `carole` | `bob` = `write` sur `dev/` ; `carole` = `admin` sur `rh/direction/` | `bob` : `git rm dev/.permissions` ; `carole` : `git rm rh/direction/.permissions` | `bob` : **Refusé (`non-autorise`)** ; `carole` : **Accepté** | Avec `carole` : `rh/direction/.permissions` supprimé ; `claire` voit `rh/direction/` **à partir de ce commit seulement** (aucune version antérieure) |
| **S09** | `[ ]` | `antoine` | Super-admin | `git rm .org/users.yaml` + push | **Refusé** : `.org/users.yaml : format : .org/users.yaml is required` | `HEAD` inchangé ; `.org/users.yaml` intact |
| **S10** | `[ ]` | `antoine` | Super-admin | `git rm .org/groups/dev.yaml` (encore référencé par `dev/.permissions`) + push | **Refusé** : `format` (groupe encore utilisé) | `HEAD` inchangé |
| **S11** | `[ ]` | `carole` vs `antoine` | Groupe non référencé `.org/groups/inutile.yaml` (préalablement créé) | `git rm .org/groups/inutile.yaml` + push | `carole` : **Refusé (`non-autorise`)** ; `antoine` : **Accepté** | Supprimé uniquement pour `antoine` |

---

### Bloc 3 — Actions intermédiaires : MODIFIER un fichier (`M01`–`M14`)

Modification de fichiers existants, commits multi-fichiers, tout-ou-rien, modification des fichiers de droits `.permissions` et `.org/`.

| ID | Statut | Acteur | Appartenance / contexte | Action exacte | Attendu côté client | Attendu côté amont |
|---|---|---|---|---|---|---|
| **M01** | `[ ]` | `bob` | `write` sur `dev/` | Modifie `dev/notes.md` + push | **Accepté** ; message, auteur et date conservés ; `git fetch` sans divergence | `HEAD` +1 ; nouveau contenu exact ; autres arbres inchangés |
| **M02** | `[ ]` | `bob` | `write` sur `dev/` (plusieurs commits dans 1 push) | Commit 1 modifie `dev/choix-tech.md`, commit 2 modifie `dev/notes.md` + push | **Accepté** | `HEAD` +2 commits linéaires ; messages/auteurs/dates conservés |
| **M03** | `[ ]` | `julien`, `bob`, `alice` | `read` uniquement sur la cible | `julien` modifie `rh/politique-rh.md` ; `bob` modifie `README.md` ; `alice` modifie `juridique/statuts.md` + push | **Refusés** : `non-autorise` | `HEAD` inchangé |
| **M04** | `[ ]` | `bob` | 2 fichiers dans le **même dossier** (`write`) | 1 commit qui modifie `dev/choix-tech.md` et `dev/notes.md` + push | **Accepté** | `HEAD` +1 ; les 2 fichiers modifiés |
| **M05** | `[ ]` | `antoine` | 2 fichiers dans **2 dossiers différents aux mêmes lecteurs** (`@all`) | 1 commit qui modifie `dev/notes.md` et `rh/politique-rh.md` + push | **Accepté** | `HEAD` +1 ; les 2 fichiers modifiés |
| **M06** | `[ ]` | `carole` (et `antoine`) | 2 fichiers dans **2 dossiers aux lecteurs différents** (protection du message de commit) | `carole` : 1 commit qui modifie `rh/politique-rh.md` (`@all`) ET `rh/direction/grille-salaires.md` (`@rh-directors` seul) + push | **Refusé** : `lecteurs-differents` (consigne de séparer par dossier) ; le même travail en **2 commits séparés** est **Accepté** | `HEAD` inchangé sur le commit mixte ; `+2` sur les 2 commits séparés |
| **M07** | `[ ]` | `bob` | **Tout-ou-rien** : 1 chemin autorisé + 1 chemin interdit dans le même commit | 1 commit qui modifie `dev/notes.md` (`write`) + `rh/politique-rh.md` (`read`) + push | **Refusé** avec une seule ligne `non-autorise` sur `rh/politique-rh.md` (**jamais** `lecteurs-differents`) | `HEAD` inchangé ; **`dev/notes.md` non modifié** |
| **M08** | `[ ]` | `claire` | **Tout-ou-rien multi-commits** : 3 commits dont seul le 2e est interdit | Commit 1 : modifie `rh/note-interne.md` (`write`) ; Commit 2 : modifie `dev/notes.md` (`read`) ; Commit 3 : modifie `rh/politique-rh.md` (`write`) + push | **Refusé** : `dev/notes.md : non-autorise` | `HEAD` inchangé ; **0 des 3 commits** écrit |
| **M09** | `[ ]` | `bob` | `write` (pas `admin`) sur `dev/` | Modifie `dev/.permissions` (ex. ajoute `julien: write` ou `bob: admin`) + push | **Refusé** : `dev/.permissions : non-autorise` | `HEAD` inchangé |
| **M10** | `[ ]` | `alice` | `admin` local sur `dev/` | Modifie `dev/.permissions` pour ajouter `julien: write` + push | **Accepté** ; puis `julien` modifie `dev/notes.md` et pousse → **Accepté** | `HEAD` +1 (puis +1 pour `julien`) |
| **M11** | `[ ]` | `claire` | **Auto-élévation dans le même push** (`write` sur `rh/` au commit de base) | Commit 1 : ajoute `claire: admin` dans `rh/.permissions` ; Commit 2 : crée `rh/prive/.permissions` + push | **Refusé** : `rh/.permissions : non-autorise` (rôles toujours calculés sur le commit de base H) | `HEAD` inchangé |
| **M12** | `[ ]` | `alice` | `admin` sur `dev/`, mais contenu de `.permissions` invalide ou hors format dossier | Modifie `dev/.permissions` avec : (a) YAML cassé, (b) clé inconnue `foo: bar`, (c) clé `files:` non supportée (dossiers uniquement), (d) rôle inconnu `owner`, (e) groupe inexistant `@fantome`, (f) fichier > 64 Kio | **Refusés** : `dev/.permissions : format : …` | `HEAD` inchangé ; le service reste sain (`/ready` = `200`) |
| **M13** | `[ ]` | `bob` | Non-admin poussant un `.permissions` invalide (ordre de priorité des motifs) | Modifie `rh/.permissions` (ou crée `rh/direction/.permissions`) avec du YAML cassé + push | **Refusé** avec **`non-autorise` seul** (pas `format`, aucune fuite) | `HEAD` inchangé |
| **M14** | `[ ]` | `carole` vs `antoine` | Modification de `.org/groups/rh.yaml` et `.org/users.yaml` | (a) `carole` ajoute `julien` dans `.org/groups/rh.yaml` ; (b) `antoine` ajoute `julien` dans `.org/groups/rh.yaml` ; (c) `antoine` pushes a `.org/users.yaml` with no `admin: true` entry | (a) **Refusé (`non-autorise`)** ; (b) **Accepté** ; (c) **Refusé (`format`, au moins 1 super-admin requis)** | Seul (b) modifie l'amont |

---

### Bloc 4 — Collisions & tentatives sur de l'existant / caché (`C01`–`C12`)

Cas où l'utilisateur tente d'ajouter un fichier sur quelque chose qui existe déjà (visible ou caché), une collision de nom/casse, ou un ajout concurrent.

| ID | Statut | Acteur | Situation | Action exacte | Attendu côté client | Attendu côté amont |
|---|---|---|---|---|---|---|
| **C01** | `[ ]` | `claire` (et `bob`) | **Fichier créé au chemin exact d'un fichier caché existant** (`rh/direction/grille-salaires.md` est invisible dans son clone) | Crée `rh/direction/grille-salaires.md` avec un autre contenu + push | **Refusé** : `rh/direction/grille-salaires.md : non-autorise` | `HEAD` inchangé ; le vrai `grille-salaires.md` strictement intact |
| **C02** | `[ ]` | `claire` | **Fichier créé au nom exact d'un dossier caché existant** (`claire` a `write` sur `rh/`, ne voit pas `rh/direction/`) | Crée un **fichier** nommé `rh/direction` + push | **Refusé** : `rh/direction : non-autorise` *(garde-fou critique : sans exclusion sans barre finale + contrôle passerelle, josh écrase le dossier caché !)* | `HEAD` inchangé ; dossier `rh/direction/` et `grille-salaires.md` intacts |
| **C03** | `[ ]` | `claire` | **Fichier créé au nom exact d'un sous-dossier caché** (`rh/archives/confidentiel/`) | Crée un **fichier** nommé `rh/archives/confidentiel` + push | **Refusé** : `rh/archives/confidentiel : non-autorise` | `HEAD` inchangé ; `rh/archives/confidentiel/audit.md` intact |
| **C04** | `[ ]` | `claire` | **Fichier créé sous un sous-dossier caché** | Crée `rh/archives/confidentiel/faux.md` + push | **Refusé** : `non-autorise` | `HEAD` inchangé ; `rh/archives/confidentiel/` intact |
| **C05** | `[ ]` | `alice` | **Collision sur l'espace personnel d'un autre utilisateur** | Crée un fichier `users/bob` ou `users/bob/notes.md` + push | **Refusé** : `non-autorise` | `HEAD` inchangé ; `users/bob/` intact |
| **C06** | `[ ]` | `claire` | **Variante de casse d'un dossier caché** | Crée `rh/Direction/plan.md` + push | **Refusé** : `rh/Direction/plan.md : non-autorise` | `HEAD` inchangé |
| **C07** | `[ ]` | `claire` | **Variante de casse d'un fichier lisible existant** (`rh/politique-rh.md` existe déjà) | Crée `rh/Politique-RH.md` + push | **Refusé** : `rh/Politique-RH.md : non-autorise` | `HEAD` inchangé |
| **C08** | `[ ]` | `alice` vs `claire` | **Variante de casse de `.permissions`** | (a) `alice` (`admin` `dev/`) crée `dev/.Permissions` ; (b) `claire` crée `rh/direction/.Permissions` | (a) **Refusé** : `dev/.Permissions : format : nom réservé…` ; (b) **Refusé** : `rh/direction/.Permissions : non-autorise` (seul motif) | `HEAD` inchangé |
| **C09** | `[ ]` | `bob` | **Deux chemins ne différant que par la casse dans un même push** | Crée `dev/Brouillon.md` et `dev/brouillon.md` dans un même push | **Refusé** : `format : nom ambigu` | `HEAD` inchangé |
| **C10** | `[ ]` | `alice` puis `bob` | **Ajout concurrent sur un fichier créé entre-temps (vue obsolète)** | `bob` clone (H1) ; `alice` crée `dev/spec.md` et pousse (H2) ; `bob` crée aussi `dev/spec.md` sur H1 et pousse | **Refusé** : `avance-rapide` (`faites git pull --rebase puis poussez à nouveau`) ; après `git pull --rebase` + résolution locale + push → **Accepté** | Sur le 1er push de `bob` : `HEAD == H2`, `dev/spec.md` d'`alice` intact |
| **C11** | `[ ]` | `carole` puis `bob` | **Ajout autorisé pendant qu'un commit caché a avancé `main`** | `bob` clone (H1) ; `carole` ajoute `rh/direction/pv.md` (H2, invisible pour `bob`) ; `bob` ajoute `dev/feature.md` depuis H1 et pousse | **Accepté** (la vue de `bob` n'a pas changé) | `HEAD` = H3 dont le parent est **H2** ; `rh/direction/pv.md` ET `dev/feature.md` sont tous deux présents |
| **C12** | `[~]` | `alice` et `bob` | **Deux pushs simultanés en parallèle** | `alice` crée `users/alice/p.md` et `bob` crée `users/bob/p.md` en parallèle depuis H1 | Au moins 1 réussit ; l'autre reçoit un refus propre (`amont`), puis réussit après `git pull --rebase` + push | Historique linéaire, 2 fichiers présents, dossiers cachés intacts |

---

### Bloc 5 — Actions avancées : Déplacements (`git mv`), Protocole Git & Dynamique des droits (`X01`–`X15`)

| ID | Statut | Acteur | Catégorie | Action exacte | Attendu côté client | Attendu côté amont |
|---|---|---|---|---|---|---|
| **X01** | `[ ]` | `bob` | Renommage simple | `git mv dev/notes.md dev/notes-v2.md` + push | **Accepté** | `HEAD` +1 ; renommage exact dans l'amont |
| **X02** | `[ ]` | `bob` | Déplacement `write` → `read` | `git mv dev/notes.md rh/notes.md` + push | **Refusé** : `rh/notes.md : non-autorise` | `HEAD` inchangé |
| **X03** | `[ ]` | `bob` | Déplacement `read` → `write` | `git mv rh/politique-rh.md dev/politique-rh.md` + push | **Refusé** : `rh/politique-rh.md : non-autorise` | `HEAD` inchangé |
| **X04** | `[ ]` | `carole` | **Déplacement exact vers un dossier fermé** (`lecteurs(dest) ⊂ lecteurs(src)`) | `git mv rh/note-interne.md rh/direction/note-interne.md` (sans modifier le contenu) + push | **Accepté** ; sur un clone neuf de `claire` et `julien`, `rh/note-interne.md` et ses anciennes versions disparaissent entièrement | `HEAD` +1 ; renommage exact dans l'amont |
| **X05** | `[ ]` | `carole` | **Déplacement + modification** vers dossier fermé dans 1 seul commit | `git mv rh/note-interne.md rh/direction/note-interne.md` + édition du fichier dans le même commit + push | **Refusé** : `lecteurs-differents` (consigne de faire `git mv` seul puis modifier dans un commit suivant) | `HEAD` inchangé |
| **X06** | `[ ]` | `carole` | **Déplacement vers un dossier plus ouvert** | `git mv rh/direction/grille-salaires.md rh/grille-salaires.md` + push | **Refusé** : `lecteurs-differents` | `HEAD` inchangé |
| **X07** | `[~]` | `alice`, `bob` | **Branches & tags** | (a) `git push origin HEAD:refs/heads/essai` ; (b) push vers branche existante cachée `refs/heads/brouillon` ; (c) `git push origin v1` ; (d) `git push origin :refs/heads/main` | **Refusés** : `branche : seule la branche main est acceptée` | `HEAD` et branches inchangés (`main` seule) |
| **X08** | `[ ]` | `bob` | **Push forcé** | `git commit --amend` puis `git push --force origin main` | **Refusé** : `avance-rapide` | `HEAD` inchangé |
| **X09** | `[ ]` | `bob` | **Options de push** | `git push -o force origin main` et `git push -o base=main origin main` (y compris client forgé envoyant des push-options sans annonce) | **Refusé** ; aucune option transmise à `josh-proxy` | `HEAD` inchangé ; commits cachés intacts |
| **X10** | `[ ]` | `bob` | **Commit de fusion (merge)** | Crée un merge commit (2 parents) sur `dev/` + push | **Refusé** : `fusion : refaites votre travail avec git pull --rebase` | `HEAD` inchangé |
| **X11** | `[ ]` | `bob` | **Lien symbolique & sous-module** | (a) `ln -s ../rh/direction/grille-salaires.md dev/lien` + push ; (b) ajout d'un `.gitmodules` + entrée gitlink `dev/sm` + push | **Refusés** : `format : liens symboliques et sous-modules refusés` | `HEAD` inchangé |
| **X12** | `[ ]` | `bob` | **Limite de taille fichier** | Fichier > 100 Mio dans `dev/` (ou dans un dossier caché → `non-autorise` seul) | **Refusé** : `fichier-trop-gros` (ou `non-autorise` si dossier caché) | `HEAD` inchangé |
| **X13** | `[~]` | `antoine` + `claire` | **Octroi dynamique & coupure dans le temps** | `claire` clone ; `antoine` ajoute `claire` à `.org/groups/rh-directors.yaml` (commit G) ; `claire` lance `git pull --ff-only` puis inspecte `git log -- rh/direction` | `git pull --ff-only` réussit ; `rh/direction/` apparaît **à partir de G uniquement** (aucune version ni message antérieur à G) ; `claire` peut désormais écrire dans `rh/direction/` | Historique cohérent |
| **X14** | `[~]` | `antoine` + `carole` | **Révocation dynamique** | `carole` a un clone ; `antoine` retire `carole` de `.org/groups/rh-directors.yaml` (commit R) ; `carole` lance `git fetch`, un clone neuf, et tente un push sur `rh/direction/grille-salaires.md` | `git fetch` affiche `(forced update)` ; clone neuf sans aucune trace de `rh/direction/` ; push **Refusé (`non-autorise`)** | `rh/direction/` intact |
| **X15** | `[ ]` | `claire` + `antoine` | **Révocation pendant un push en cours** | Les contrôles du push de `claire` sur `rh/` lisent H1 ; avant l'écriture finale, `antoine` retire `claire` de `@rh` (H2) | Push de `claire` **Refusé (`amont`)** | `HEAD == H2`, rien du push de `claire` écrit |

---

## 4. Décisions d'architecture actées

1. **Granularité dossier uniquement** : pas de `files:` (toute clé `files:` est refusée avec le code `format`).
2. **Suppression de dossier avec sous-dossier caché (`S07`)** : acceptée pour les fichiers visibles ; tout sous-dossier caché est strictement préservé dans l'amont.
3. **`@all` intégré** : tout utilisateur authentifié est automatiquement couvert par `@all`, sans fichier `.org/groups/all.yaml` (ce nom est réservé et refusé). `.org/` est réservé aux super-admins en écriture et n'est pas exposé si la vue est vide (`403`).
4. **Hors périmètre agents** : aucun compte `agent-*` ni `.org/agents.yaml` pour ce lot.
5. **Format des refus et priorité** : `remote: git-acl: refusé : <chemin> : <code> : <explication>` ; priorité stricte `non-autorise` > `format` > `lecteurs-differents`, zéro fuite d'existence.
6. **Séparation E2E vs déploiement Railway** : le banc E2E CI tourne en `IDENTITY_PROVIDER=dev` (sans OIDC) devant un dépôt Git local en conteneur ; le déploiement privé Railway utilise la même image Docker générique (publiée uniquement en registre privé) en `IDENTITY_PROVIDER=oidc`.
