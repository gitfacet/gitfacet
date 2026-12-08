# Spécification du protocole — commande par commande

Le client utilise **le vrai binaire `git`** via HTTPS Smart Protocol (`git-upload-pack` / `git-receive-pack`) pointant vers `https://git.company.internal/<org>.git`. Aucun client Git modifié n'est requis.

---

## 1. Vue d'ensemble des opérations

| Commande | Côté client | Côté proxy (`git-acl-proxy`) | Poids réseau typique |
|---|---|---|---|
| `git clone` | Standard (`--filter=blob:none`, et `--depth=1` en sandbox) | Auth → `birth_commit` → `upload-pack` filtré | Quelques Mo en sandbox (1–2 s) |
| `git add` / `commit` / `worktree` / `stash` | 100 % local, offline | Aucun appel | 0 o |
| `git pull` (normal) | Standard (`pull.rebase true`) | `have G_old` → deltas filtrés | Quelques Ko (fast-forward) |
| `git pull` (partage `T10`) | Standard | `G1..G9` intacts → envoie `G10` + blobs du dossier partagé | Taille du nouveau dossier (fast-forward) |
| `git pull` (révocation `T15`) | `pull --rebase` + GC local sur poste durable | `have G14` → renvoie métadonnées `G10'..G15'` sans re-transférer les blobs inchangés | Quelques Ko (forced-update) |
| `git push` | Standard | `pre-receive` ACLs → `unapply` → retry sérialisé sur GitHub | Quelques Ko |
| `git merge` / `rebase` / `cherry-pick` | Standard (par ref/branche pour le travail d'un collègue) | Projection des branches distantes dans l'espace de SHAs de l'utilisateur | Quelques Ko |

---

## 2. Détail protocole par commande

### `git clone`
- **Poste durable (Mac / Linux / IDE) :**
  ```bash
  git clone --filter=blob:none https://git.company.internal/company.git
  git config pull.rebase true
  ```
  Télécharge uniquement l'historique filtré de l'utilisateur (commits + arbres) et les blobs de `HEAD`. Les anciens blobs ne sont téléchargés à la demande que lors d'un `git show` ou `git diff` historique.
- **Sandbox éphémère (agent IA / Fly / conteneur jetable) :**
  ```bash
  git clone --depth=1 --filter=blob:none https://git.company.internal/company.git
  ```
  Télécharge uniquement le snapshot autorisé à `HEAD` (~quelques Mo, 1–2 s). Pas besoin de gérer de purge historique locale : la sandbox meurt en fin de session.

---

### `git add`, `git commit`, `git worktree`, `git stash`, `git diff`, `git status`
- **100 % locaux et offline.**
- Un agent peut ouvrir plusieurs `git worktree` sur la même machine, faire des commits partiels (`git add -p`), `stash` un brouillon, comparer des branches — exactement comme dans un repo Git classique, avec zéro latence réseau.

---

### `git pull` — les 3 scénarios

#### A. Cas normal (nouveaux commits sur des fichiers autorisés)
1. Le client négocie `have G_old` via Git Protocol v2 (`git-upload-pack`).
2. Le proxy calcule les commits filtrés entre `G_old` et `HEAD` (les commits touchant uniquement des dossiers invisibles sont ignorés).
3. **Fast-forward pur**, quelques Ko.

#### B. Ajout d'un droit à `T10` (partage d'un dossier `hr/`)
1. `birth_commit(u, hr/)` vaut `M10`.
2. Pour `M1..M9`, le filtre `:rev(<=M9:empty)[::hr/]` exclut toujours `hr/` → les SHAs **`G1..G9` sont strictement inchangés**.
3. Le proxy envoie `G10` (parent = `G9`) + uniquement les blobs de `hr/` à `M10`.
4. **Fast-forward pur (`G9 → G10`), zéro réécriture, zéro re-téléchargement des autres dossiers.**

#### C. Révocation d'un droit à `T15` (retrait de `hr/` du présent ET de l'historique)
1. `birth_commit(u, hr/)` passe à `None`.
2. Les commits `G10'..G15'` prennent de nouveaux SHAs (sans `hr/`), tandis que `G1..G9` restent intacts.
3. **Pourquoi on NE re-télécharge PAS les 2 Go du reste du dépôt :**
   - Le client annonce `have G14` (son ancien `origin/main`) et `have G9`.
   - Dans le cache overlay du proxy, `G14` pointe vers les **mêmes SHAs d'arbres et de blobs** pour tous les dossiers inchangés (`ops/`, `skills/`, `marketing/`).
   - `git-upload-pack` reconnaît ces objets communs via `have G14` et n'envoie sur le réseau que **les quelques Ko d'objets commits + arbres racines réécrits** (`G10'..G15'`).
   - *(Même après un redémarrage à froid du cache proxy, `have G9` coupe la négociation à `T9`, et `--filter=blob:none` évite de re-transférer les blobs historiques.)*
4. **Côté poste durable :**
   - `origin/main` subit un *forced update* (`+ G14...G15'`). Avec `pull.rebase true`, Git 2.38+ recale automatiquement les éventuels commits locaux non poussés via fork-point sur `G15'`.
   - Pour purger physiquement les vieux objets `hr/` du `.git/objects` local (que Git garde par défaut 90 jours via le reflog), le proxy émet un en-tête/sideband `X-Git-ACL-Revoked: true` et un hook/helper léger exécute :
     ```bash
     git reflog expire --expire=now --all && git gc --prune=now
     ```
   - **En sandbox éphémère :** aucun GC nécessaire, le conteneur est détruit.

```mermaid
sequenceDiagram
  participant C as Client (Alice)
  participant P as git-acl-proxy
  Note over C: Possède G1..G14 (2 Go de blobs ops/ + skills/ + hr/)
  Note over P: Révocation hr/ à M15 → G10'..G15' (sans hr/)
  C->>P: git fetch (have G14, have G9)
  Note over P: ops/ et skills/ ont les MÊMES tree/blob SHAs dans G14 et G15' !
  P-->>C: Packfile = UNIQUEMENT commits G10'..G15' + arbres racines (~15 Ko)<br/>+ forced update origin/main + signal révocation
  C->>C: pull --rebase + reflog expire + git gc --prune=now (hr/ purgé du disque)
```

---

### `git push` — les 4 cas

1. **Contrôles `pre-receive` :** droits `write`/`admin` par chemin, protection `.org/groups/`, protection des enfants cachés `inherit: false`, contrôle `push_mode: pr` sur `main`, validation YAML.
2. **`unapply` + sérialisation sur GitHub :**
   - Le proxy récupère le dernier `refs/heads/<branch>` sur GitHub et applique les commits filtrés d'Alice par-dessus (en préservant tous les chemins hors de sa vue).
   - **Concurrence entre équipes disjointes :** si Bob (équipe `hr`) a poussé sur `main` 200 ms avant Alice (équipe `ops`), GitHub rejette le 1er essai en non-fast-forward ; le proxy **réessaie automatiquement** (verrou court / backoff 3–5 essais) car `filter(new_main, alice)` vaut toujours `G_old` → **transparent pour Alice !**
   - **Concurrence sur un même dossier visible :** `filter(new_main, alice) != G_old` → rejet Git standard `non-fast-forward` → Alice fait `git pull --rebase && git push` (résolution de conflit Git native).
3. **Roundtrip SHA :** tant que le commit poussé ne modifie pas la propre visibilité d'Alice, `filter(M_new, alice) == A_local` au bit près → zéro `REWRITE` côté client.
4. **Branches & PRs (`push_mode: pr`) :** `git checkout -b feat/new-skill && git push origin feat/new-skill` pousse la branche traduite sur GitHub (ex. `feat/new-skill`) et peut ouvrir une PR GitHub standard avec CI et reviews.

---

### `git merge`, `git rebase`, `git cherry-pick`

- **Travail sur ses propres branches locales :** 100 % Git natif, aucune différence.
- **Intégrer le travail d'un collègue (Bob → Alice) :**
  - ❌ **Ne pas faire** `git cherry-pick <sha_local_de_bob>` : le SHA local de Bob dépend de la vue de Bob et n'existe pas dans l'espace de SHAs d'Alice.
  - ✅ **Faire par ref distante :**
    ```bash
    git fetch origin feat/bob
    git cherry-pick origin/feat/bob   # ou git merge / git rebase origin/feat/bob
    ```
    Le proxy projette `feat/bob` dans l'espace de SHAs d'Alice (avec le bon ancêtre commun sur `main`, filtré aux seuls fichiers autorisés à Alice). Si `feat/bob` ne touche que des fichiers invisibles pour Alice, la branche apparaît vide ou masquée (zéro fuite).

---

## 3. Gros fichiers (Phase 2 — hors MVP `skills`)

Dans `josh-proxy` nu, `/info/lfs` renvoie un `307 Redirect` direct vers GitHub — inutilisable quand les utilisateurs n'ont pas d'accès direct au repo GitHub privé.

En phase 2, `git-acl-proxy` résout ça proprement sans changer le modèle :
- Les gros fichiers sont stockés comme **pointeurs versionnés dans Git** (format Git LFS ou pointeurs S3 / Google Drive).
- Le proxy intercepte `/info/lfs/objects/batch` (ou l'endpoint de téléchargement) et vérifie qu'au moins un chemin pointant vers cet OID à `HEAD` est dans `Perm(HEAD, user)` avant de signer une **URL pré-signée courte durée (60 s)** vers le stockage objet (S3 / Drive).
- Le système de fichiers et le système d'autorisation restent donc **strictement couplés** même pour les binaires de plusieurs centaines de Mo.
