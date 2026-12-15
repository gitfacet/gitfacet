# Plan de test manuel de référence — Onboarding & CLI E2E (`staging` et `demo`)

Document de référence à suivre avant chaque validation manuelle sur `staging` et `demo`. Tous les libellés d'interface (en anglais) et commandes CLI (`gfct`, `git`) correspondent au comportement déployé.

## Environnements de test

| Environnement | Web / émetteur Better Auth | Passerelle Git | Usage |
|---|---|---|---|
| **Staging (principal)** | `https://staging.gitfacet.com` | `https://git-staging.gitfacet.com` | Onboarding complet, UI web, multi-locataires, CLI `gfct` & multi-branches |
| **Démo OSS** | `https://gitfacet.com` | `https://demo.gitfacet.com` | Smoke test mono-dépôt (`gitfacet/e2e-tenant-a`) authentifié sur l'émetteur prod |
| **Production** | `https://gitfacet.com` | `https://git.gitfacet.com` | Hors campagne de test destructive ; réservé aux vrais comptes |

---

## 0. Pré-requis et remise à zéro (à faire avant chaque campagne)

### 0.1 Outils et santé des services
- [ ] Vérifier que `gfct` est disponible localement (`gfct --version` ; sinon `cargo install --path cli` depuis la racine du dépôt).
- [ ] Vérifier que `staging` et `demo` répondent HTTP `200` :
  ```bash
  curl -fsS https://staging.gitfacet.com/api/health && echo
  curl -fsS -o /dev/null -w "git-staging /ready: %{http_code}\n" https://git-staging.gitfacet.com/ready
  curl -fsS -o /dev/null -w "demo /ready: %{http_code}\n" https://demo.gitfacet.com/ready
  ```

### 0.2 Remise à zéro avant de rejouer l'onboarding de zéro
GitFacet autorise un seul workspace par installation GitHub (sinon l'erreur `already_linked` apparaît). Avant de tester un nouvel onboarding :

1. **Déconnecter l'installation dans l'ancien workspace staging** :
   - [ ] Aller sur `https://staging.gitfacet.com/<ancien-workspace>` → sur la carte de l'installation GitHub, cliquer **Disconnect** → **Confirm**.
   - [ ] *(Optionnel, pour tester la 1ʳᵉ installation vierge de la GitHub App)* : sur GitHub, ouvrir *Settings → Applications → Installed GitHub Apps → GitFacet Staging* et cliquer **Uninstall**.
2. **Nettoyer et préparer les dépôts GitHub jetables** :
   - [ ] Supprimer ou archiver les dépôts jetables des campagnes précédentes (`qa-create-*`, `qa-link-*`).
   - [ ] Créer un dépôt privé jetable **`<owner>/qa-link-existing`** (pour le scénario 2A) avec un commit initial sur `main` contenant `README.md`, `dev/notes.md` et `direction/secret.md` — **sans** dossier `.org/` ni fichier `.permissions`.
3. **Isoler le navigateur** :
   - [ ] Ouvrir une fenêtre de navigation privée (ou se déconnecter de `staging.gitfacet.com`) pour démarrer sans session active.
4. **Nettoyer le poste local (`gfct` et clones)** :
   ```bash
   gfct auth logout --url https://git-staging.gitfacet.com
   gfct auth logout --url https://demo.gitfacet.com
   rm -rf /tmp/gfct-manual-*
   gfct auth whoami
   ```
   - [ ] **Attendu** : aucun profil actif restant sur `git-staging.gitfacet.com` ni sur `demo.gitfacet.com`.

---

## 1. Onboarding A — Créer un nouveau dépôt (*Create a new repository*)

**Objectif** : valider de bout en bout la création de compte Better Auth, la création de workspace, l'installation de la GitHub App staging et l'initialisation d'un dépôt créé vide depuis l'UI.

### 1.1 Compte Better Auth (`/sign-up`)
- [ ] Ouvrir `https://staging.gitfacet.com/sign-up`.
- [ ] Saisir prénom/nom, un email de test (ex. `antoine+qa1@…`), un mot de passe (au moins 10 caractères) et valider.
- [ ] Récupérer le code OTP à 6 chiffres reçu par email et cliquer **Verify and continue**.
- [ ] **Attendu** : redirection automatique vers `https://staging.gitfacet.com/onboarding` à l'étape **Workspace**.

### 1.2 Étape `Workspace`
- [ ] Saisir un nom de workspace (ex. `QA <date>`) et valider.
- [ ] **Attendu** : création du workspace `<workspace>` et passage automatique à l'étape **GitHub**.

### 1.3 Étape `GitHub`
- [ ] Cliquer **Connect GitHub**.
- [ ] Sur GitHub, installer **GitFacet Staging** sur le compte ou l'organisation de test (choisir **Only select repositories** si l'on veut valider aussi l'ajout sélectif de dépôts).
- [ ] **Attendu** : retour sur `/onboarding` avec l'installation affichée en vert, puis clic sur **Choose repositories**.

### 1.4 Étape `Repositories` — chemin « Create a new repository »
- [ ] Ouvrir le panneau **Create a new repository** (ouvert automatiquement si aucun dépôt n'est accessible).
- [ ] Sélectionner le compte GitHub, entrer le nom `qa-create-01`, laisser **Private repository** coché.
- [ ] Suivre les étapes affichées :
  1. Cliquer **Create it on GitHub** → créer le dépôt **vide** sur GitHub (sans README ni `.gitignore`).
  2. *(Si l'app est configurée sur `Only select repositories`)* cliquer **Give GitFacet access to it** sur GitHub et ajouter `<owner>/qa-create-01`.
  3. Revenir sur GitFacet et cliquer **Refresh** → `<owner>/qa-create-01` apparaît dans la liste.
- [ ] Activer le switch de `<owner>/qa-create-01`.
- [ ] Cliquer **Set up your access** → valider l'écran **Verify my GitHub access** si GitHub demande la preuve d'accès en écriture.
- [ ] Dans la modale **Add yourself to `<owner>/qa-create-01`** :
  - Vérifier le diff (`empty_repo` : `.org/identities.yaml` v3 avec `admin: true` et ton `email`, `.permissions` racine avec `"@all": read` et `<ton-nom>: admin`, et `README.md`).
  - Cliquer **Commit**.
- [ ] **Attendu** : le statut passe à `You have access as <ton-nom>` et 3 commits d'initialisation apparaissent sur `main` côté GitHub.

### 1.5 Étapes `Team` → `Done`
- [ ] Cliquer **Invite your team**.
- [ ] *(Recommandé pour le scénario 3)* Inviter un 2ᵉ email de test en membre, sinon cliquer **Skip for now** → **Finish**.
- [ ] **Attendu** : l'écran **Your workspace is ready** affiche les deux commandes à copier :
  - `gfct auth login --url https://git-staging.gitfacet.com/<workspace>/gh/<owner>/qa-create-01.git`
  - `git clone https://git-staging.gitfacet.com/<workspace>/gh/<owner>/qa-create-01.git`

---

## 2. Onboarding B — Lier un dépôt GitHub existant

**Objectif** : vérifier qu'un dépôt qui contient déjà des commits s'initialise proprement sans altérer ses fichiers existants ni écraser les permissions d'équipe.

### 2.1 Cas A — Dépôt existant sans `.org/` ni `.permissions` (`needs_bootstrap`)
- [ ] Revenir sur `https://staging.gitfacet.com/onboarding?step=repos` (ou passer par `/<workspace>`).
- [ ] Cliquer **Add repositories on GitHub** → autoriser `<owner>/qa-link-existing` dans **GitFacet Staging** → revenir et cliquer **Refresh**.
- [ ] Activer le switch de `<owner>/qa-link-existing`.
- [ ] Cliquer **Set up your access** (et **Verify my GitHub access** si demandé), vérifier dans le diff que seuls `.org/identities.yaml` et `.permissions` sont créés, puis cliquer **Commit**.
- [ ] **Attendu** :
  - Sur GitHub, un commit `chore(onboarding): initialize GitFacet access for <ton-nom>` s'ajoute sur `main`.
  - `README.md`, `dev/notes.md` et `direction/secret.md` existants sont intacts.
  - Le statut affiche `You have access as <ton-nom>`.

### 2.2 Cas B — Dépôt déjà initialisé où ton compte est absent (`needs_member`)
- [ ] *(Optionnel)* Activer un dépôt existant qui possède déjà `.org/identities.yaml` (ou `.org/users.yaml` v2) géré par un autre admin, sans ton email.
- [ ] Cliquer **Set up your access** (ou **Add yourself** sur `/<workspace>/gh/<owner>/<repo>`).
- [ ] **Attendu** : la modale n'affiche que tes propres lignes ajoutées à `.org/identities.yaml` (sans exposer les autres membres) et t'accorde `admin` sur la racine `.permissions` (sans te marquer `admin: true` super-admin), puis `Commit` pousse sans écraser les autres règles.

### 2.3 Vérification Web (Explorateur & Équipe)
- [ ] Ouvrir `/<workspace>/gh/<owner>/qa-link-existing` puis parcourir l'arborescence et les liens **Read** (`/read/...`).
- [ ] Ouvrir `/<workspace>/settings/team` et vérifier les trois onglets :
  - **People** (`?tab=people`) : liste des membres / invitations.
  - **Service accounts** (`?tab=services`) : création de comptes `agent-*` et génération/révocation de client secrets.
  - **Identities** (`?tab=identities`) : correspondance par dépôt dans `.org/identities.yaml`.

---

## 3. Parcours connecté — Opérations quotidiennes via CLI (`gfct`) sur Staging

**Objectif** : une fois l'onboarding terminé, vérifier tout le cycle Git/CLI avec `gfct`, les contrôles de droits, les refus sans fuite d'information et le support multi-branches (`#118`).

### 3.1 Connexion CLI
```bash
URL="https://git-staging.gitfacet.com/<workspace>/gh/<owner>/qa-link-existing.git"
gfct auth login --url "$URL"
gfct auth whoami
```
- [ ] **Attendu** :
  - Le navigateur s'ouvre sur `staging.gitfacet.com` (déjà connecté → retour sur `127.0.0.1` après consentement si demandé).
  - `gfct auth whoami` indique `token_status: valid`, ton email, mode `browser` et issuer `https://staging.gitfacet.com/api/auth`.
- [ ] *(Optionnel)* Tester le mode sans callback loopback :
  ```bash
  gfct auth login --url "$URL" --device
  ```
  puis saisir le code sur `https://staging.gitfacet.com/device`.

### 3.2 Préparation des zones ACL et d'une 2ᵉ identité (avec le profil super-admin)
- [ ] Pour tester un 2ᵉ acteur avec droits restreints, préparer d'abord son compte dans l'UI Web (cela crée un commit dans `.org/identities.yaml` sur GitHub ; il est donc plus simple de cloner ensuite) :
  - **Option Service Account** *(le plus rapide, sans 2ᵉ navigateur)* : dans `/<workspace>/settings/team?tab=services`, créer `agent-qa`, puis cliquer **Add a secret** et copier `GITFACET_CLIENT_ID` et `GITFACET_CLIENT_SECRET`. *(Note : `@all` exclut les comptes `type: service`, il faut donc explicitement leur donner `read` à la racine et `write` sur `dev/`.)*
  - **Option 2ᵉ utilisateur** : accepter l'invitation envoyée à l'étape 1.5, puis l'ajouter dans `.org/identities.yaml` (sous `/<workspace>/settings/team?tab=identities` ou directement via Git) avec nom `bob` (sans `admin: true`).
- [ ] Cloner en super-admin puis configurer et pousser les permissions sur `main` :
  ```bash
  git clone "$URL" /tmp/gfct-manual-admin
  cd /tmp/gfct-manual-admin
  ```
  - `/.permissions` : `"@all": read` et `<ton-nom-admin>: admin` (ajouter aussi `agent-qa: read` si option Service Account)
  - `dev/.permissions` : `version: 2`, `grants: { agent-qa: write }` (ou `bob: write`)
  - `direction/.permissions` : `version: 2`, `inherit: false`, `grants: { <ton-nom-admin>: admin }`
  ```bash
  git add -A && git commit -m "setup: qa ACL zones" && git push origin main
  ```
- [ ] **Attendu** : push accepté sur `main`.

### 3.3 Lecture filtrée avec la 2ᵉ identité
- Avec **Service Account** :
  ```bash
  GITFACET_CLIENT_ID="<id>" GITFACET_CLIENT_SECRET="<secret>" \
    gfct auth login --url "$URL" --profile qa-writer
  gfct auth whoami --url "$URL"
  git clone "$URL" /tmp/gfct-manual-writer
  ```
- *(Ou avec un 2ᵉ utilisateur humain : `gfct auth login --url "$URL" --profile qa-writer` dans une fenêtre privée, puis `git clone`.)*
- [ ] **Attendu** :
  - `README.md` et `dev/notes.md` sont présents dans `/tmp/gfct-manual-writer`.
  - `direction/` est **absent** du working tree **et** introuvable dans `git -C /tmp/gfct-manual-writer log --all --stat`.

### 3.4 Écritures autorisées, refus de sécurité et protection de `main`
Depuis `/tmp/gfct-manual-writer` (profil `qa-writer`) :

1. **Écriture autorisée sur `main`** :
   ```bash
   cd /tmp/gfct-manual-writer
   printf 'ligne qa\n' >> dev/notes.md
   git add dev/notes.md && git commit -m "qa: allowed write in dev/"
   git push origin main
   ```
   - [ ] **Attendu** : accepté, visible dans `/tmp/gfct-manual-admin` après `git pull`.
2. **Intrusion hors périmètre** :
   ```bash
   mkdir -p direction && printf 'secret\n' > direction/intrus.md
   git add direction/intrus.md && git commit -m "qa: intrusion"
   git push origin main
   ```
   - [ ] **Attendu** : refusé (`remote: git-acl: denied: direction/intrus.md: unauthorized: write not allowed on this path`). Nettoyage local : `git reset --hard HEAD~1`.
3. **Modification `.permissions` sans droit `admin`** :
   ```bash
   printf '\n# edit\n' >> dev/.permissions
   git add dev/.permissions && git commit -m "qa: permissions edit"
   git push origin main
   ```
   - [ ] **Attendu** : refusé (`unauthorized`). Nettoyage local : `git reset --hard HEAD~1`.
4. **Refus tag et force-push sur `main`** :
   ```bash
   git push origin HEAD:refs/tags/v-qa
   git commit --amend -m "qa: rewrite" --allow-empty
   git push --force origin HEAD:main
   ```
   - [ ] **Attendu** : tag refusé (`branch: only valid refs/heads/<branch> names are accepted`), force-push sur `main` refusé (`fetch first`). Nettoyage local : `git reset --hard origin/main`.

### 3.5 Cycle multi-branches (`#118`)
Toujours depuis `/tmp/gfct-manual-writer` (non super-admin) :

1. **Création de branche feature par un écrivain autorisé** :
   ```bash
   git checkout -b feat/qa-branch
   printf 'feature qa\n' >> dev/notes.md
   git add dev/notes.md && git commit -m "qa: feat branch commit"
   git push origin HEAD:refs/heads/feat/qa-branch
   git ls-remote origin
   ```
   - [ ] **Attendu** : création acceptée ; `git ls-remote origin` liste `refs/heads/main` et `refs/heads/feat/qa-branch` (aucun tag). Sur GitHub, `direction/secret.md` est inchangé sur `feat/qa-branch`.
2. **Suppression de branche refusée pour un non-super-admin** :
   ```bash
   git push origin :refs/heads/feat/qa-branch
   ```
   - [ ] **Attendu** : refusé (`unauthorized`).
3. **Suppression acceptée pour le super-admin & protection `main`** :
   ```bash
   gfct auth switch --url "$URL" --profile <ton-profil-admin>
   cd /tmp/gfct-manual-admin
   git fetch origin
   git push origin :refs/heads/feat/qa-branch
   git push origin :main
   ```
   - [ ] **Attendu** : `:refs/heads/feat/qa-branch` est supprimée (disparaît de `git ls-remote origin` et de GitHub) ; `:main` est refusée (`the default branch cannot be deleted`).

### 3.6 Déconnexion CLI et révocation Service Account
```bash
gfct auth logout --url "$URL"
git -C /tmp/gfct-manual-admin ls-remote origin
```
- [ ] **Attendu** : `git ls-remote` échoue faute de jeton (`401`).
- [ ] *(Si Service Account testé)* : dans `/<workspace>/settings/team?tab=services`, cliquer **Revoke** sur le secret créé en 3.2 et vérifier que `GITFACET_CLIENT_ID=... GITFACET_CLIENT_SECRET=... gfct auth login --url "$URL"` échoue désormais.

---

## 4. Smoke test sur la Démo OSS (`https://demo.gitfacet.com`)

**Objectif** : valider que la passerelle démo OSS fonctionne avec Better Auth production (`https://gitfacet.com/api/auth`) et le dépôt `gitfacet/e2e-tenant-a`.

1. **Compte Better Auth prod** :
   - Dans `.org/users.yaml` de `gitfacet/e2e-tenant-a`, `antoine` (`admin: true`) utilise `asauvage2@gmail.com`.
   - [ ] S'assurer que le compte `asauvage2@gmail.com` existe et est vérifié sur `https://gitfacet.com/sign-up` (ou `/sign-in`).
2. **CLI + test multi-branches non destructif sur `demo.gitfacet.com`** :
   ```bash
   gfct auth login --url https://demo.gitfacet.com
   gfct auth whoami --url https://demo.gitfacet.com
   git clone https://demo.gitfacet.com/gitfacet/e2e-tenant-a.git /tmp/gfct-manual-demo
   cd /tmp/gfct-manual-demo
   git ls-remote origin
   git checkout -b test-demo-qa
   printf 'demo qa\n' >> dev/demo-qa.md
   git add dev/demo-qa.md && git commit -m "qa: demo branch test"
   git push origin HEAD:refs/heads/test-demo-qa
   git push origin :refs/heads/test-demo-qa
   ```
- [ ] **Attendu** : login OIDC prod `OK`, clone `OK`, création puis suppression de `refs/heads/test-demo-qa` acceptées, `main` inchangé.
- [ ] Nettoyage :
  ```bash
  gfct auth logout --url https://demo.gitfacet.com
  rm -rf /tmp/gfct-manual-demo
  ```

---

## 5. Nettoyage post-campagne & Journal des campagnes

### Nettoyage de fin de test
- [ ] Supprimer les dépôts jetables créés sur GitHub (`qa-create-01`, `qa-link-existing`, ou recréer proprement `qa-link-existing` pour la prochaine passe).
- [ ] Déconnecter ou archiver le workspace `qa-<date>` sur `staging.gitfacet.com` si inutile.
- [ ] Vérifier qu'aucun secret/token ne reste en local (`rm -rf /tmp/gfct-manual-*`, `gfct auth whoami`).

### Journal des campagnes

| Date | SHA / Version | Testeur | Env | Scénario 1 (Création) | Scénario 2 (Liaison) | Scénario 3 (CLI & M1–M3) | Scénario 4 (Démo) | Tickets / Remarques |
|---|---|---|---|---|---|---|---|---|
| 2026-12-15 | `041602b2` | Antoine | `staging` + `demo` | _À exécuter_ | _À exécuter_ | _À exécuter_ | _À exécuter_ | |
