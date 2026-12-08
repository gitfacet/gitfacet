# Spécification du protocole — commande par commande

Le client utilise **le vrai binaire `git`** via HTTPS Smart Protocol (`git-upload-pack` / `git-receive-pack`) pointant vers l'URL du conteneur serverless (`https://git.my-company.com/company-brain.git`). Aucun client Git modifié n'est requis.

---

## 1. Vue d'ensemble des opérations

| Commande | Côté client | Côté serveur (`git-acl` serverless) | Poids réseau typique |
|---|---|---|---|
| `git clone` | Standard (`--filter=blob:none`, et `--depth=1` en sandbox) | Connexion OpenID Connect (OIDC, « Se connecter avec Google ») avec Google Workspace → `birth_commit` → `upload-pack` filtré depuis GitHub | Quelques Mo en sandbox (1–2 s) |
| `git add` / `commit` / `worktree` / `stash` | 100 % local, offline | Aucun appel | 0 o |
| `git pull` (normal) | Standard (`pull.rebase true`) | `have G_old` → deltas filtrés | Quelques Ko (fast-forward) |
| `git pull` (partage `T10`) | Standard | `G1..G9` intacts → envoie `G10` + blobs du dossier partagé | Taille du nouveau dossier (fast-forward) |
| `git pull` (révocation `T15`) | `pull --rebase` + GC local sur poste durable | `have G9` (et `have G14` si instance chaude) → renvoie métadonnées `G10'..G15'` sans re-télécharger les blobs anciens | Quelques Ko avec `--filter=blob:none` |
| `git push` | Standard (direct sur `main` en Phase 1) | `pre-receive` ACLs → `unapply` → retry sérialisé vers GitHub | Quelques Ko |
| `git merge` / `rebase` / `cherry-pick` | Standard (par branche distante pour le travail d'un collègue) | Projection des branches distantes dans l'espace de SHAs de l'utilisateur | Quelques Ko |

---

## 2. Détail protocole par commande

### `git clone`
- **Poste durable (Mac / Linux / IDE) :**
  ```bash
  git clone --filter=blob:none https://git.my-company.com/company-brain.git
  git config pull.rebase true
  ```
  Télécharge uniquement les commits/arbres filtrés et les blobs de `HEAD`. Les anciens blobs ne sont téléchargés à la demande que lors d'un `git show` historique.
- **Sandbox éphémère (Agent IA / conteneur jetable) :**
  ```bash
  git clone --depth=1 --filter=blob:none https://git.my-company.com/company-brain.git
  ```
  Télécharge uniquement l'état autorisé à `HEAD` (~quelques Mo, 1–2 s). Aucune purge locale nécessaire à la révocation : la sandbox meurt en fin de session.

---

### `git add`, `git commit`, `git worktree`, `git stash`, `git diff`, `git status`
- **100 % locaux et offline.**
- Un agent peut créer plusieurs `git worktree` en local, faire des commits partiels (`git add -p`), `stash` un brouillon, travailler sur des branches locales pour isoler ses essais puis merger/rebaser avant de pousser sur `main`.

---

### `git pull` — les 3 scénarios

#### A. Cas normal (nouveaux commits sur des fichiers autorisés)
1. Le client négocie `have G_old` via Git Protocol v2 (`git-upload-pack`).
2. Le conteneur serverless synchronise son `/tmp` depuis GitHub (instantané si chaud ; démarrage à froid visé < 5 s sur le MVP `skills`, voir le tableau de la Phase 0 dans `roadmap.md`) et renvoie les deltas filtrés depuis `G_old`.
3. **Fast-forward pur**, quelques Ko.

#### B. Ajout d'un droit à `T10` (partage d'un dossier `hr/`)
1. `birth_commit(u, hr/)` vaut `M10`.
2. Pour `M1..M9`, `:rev(<=M9:empty)[::hr/]` exclut toujours `hr/` → les SHAs **`G1..G9` sont strictement inchangés**.
3. Le proxy envoie `G10` (parent = `G9`) + uniquement les blobs de `hr/` à `M10`.
4. **Fast-forward pur (`G9 → G10`), zéro réécriture, zéro re-téléchargement des autres dossiers.**

#### C. Révocation d'un droit à `T15` (retrait de `hr/` du présent ET de l'historique)
1. `birth_commit(u, hr/)` passe à `None`.
2. Les commits `G10'..G15'` prennent de nouveaux SHAs (sans `hr/`), tandis que **`G1..G9` restent intacts**.
3. **Pourquoi on NE re-télécharge PAS 2 Go :**
   - `have G9` est toujours reconnu (même après un cold start serverless où `/tmp` est neuf !) → tout l'historique `T1..T9` est sauté.
   - Si l'instance est chaude, `have G14` fait également reconnaître tous les blobs/arbres inchangés entre `T10` et `T15` ; et avec `--filter=blob:none`, aucun blob historique n'est de toute façon re-téléchargé.
   - Seuls les quelques Ko d'objets commits + arbres racines `G10'..G15'` transitent.
4. **Côté poste durable :**
   - `origin/main` fait un *forced update* (`+ G14...G15'`). Avec `pull.rebase true`, Git 2.38+ recale proprement les éventuels commits locaux non poussés.
   - Pour purger physiquement les anciens objets `hr/` du `.git/objects` local (conservés par le reflog par défaut), un hook/helper léger déclenché sur signal serveur exécute :
     ```bash
     git reflog expire --expire=now --all && git gc --prune=now
     ```
   - **En sandbox éphémère :** aucun GC nécessaire, le conteneur est détruit.

```mermaid
sequenceDiagram
  participant C as Client (Alice)
  participant P as git-acl (Docker serverless)
  Note over C: Possède G1..G14 (--filter=blob:none)
  Note over P: Révocation hr/ à M15 → G10'..G15' (sans hr/)
  C->>P: git fetch (have G14, have G9)
  Note over P: G1..G9 intacts ; blobs ops/ et skills/ ont les MÊMES SHAs
  P-->>C: Packfile = UNIQUEMENT commits G10'..G15' + arbres racines (~Ko)<br/>+ forced update origin/main
  C->>C: pull --rebase + reflog expire + git gc --prune=now (hr/ purgé)
```

---

### `git push` — direct sur `main` (Phase 1) et concurrence

1. **Contrôles `pre-receive` :** droits `write`/`admin` par chemin (surcharges par fichier `files:` comprises, cf. `permissions-spec.md`), protection `.org/groups/`, protection des enfants cachés `inherit: false` (`403` sur suppression/renommage parent), validation YAML.
2. **`unapply` + retry vers GitHub :**
   - Le proxy récupère le dernier `refs/heads/main` sur GitHub et applique les commits filtrés d'Alice par-dessus (préservant tous les chemins hors de sa vue).
   - **Équipes disjointes au même instant :** si Bob (équipe `hr`) a poussé 200 ms avant Alice (équipe `ops`), GitHub rejette le 1er essai en non-fast-forward ; le proxy **réessaie automatiquement** (3–5 essais courts) car `filter(new_main, alice)` vaut toujours `G_old` → **transparent pour Alice**.
   - **Conflit sur un même dossier visible :** `filter(new_main, alice) != G_old` → rejet Git standard `non-fast-forward` → Alice fait `git pull --rebase && git push` (résolution de conflit Git native).
3. **Roundtrip SHA :** tant que le commit ne modifie pas la propre visibilité d'Alice, `filter(M_new, alice) == A_local` au bit près → zéro `REWRITE` côté client.
4. **Gouvernance par Change Request (Phase 2) :** en Phase 1 tout passe en écriture directe sur `main` (les admins créent/éditent users et `.permissions` par commit direct sur `main`) ; en Phase 2 le front-end Web ajoute des Change Requests avec droits d'accès et `push_mode: pr`.

---

### `git merge`, `git rebase`, `git cherry-pick`

- **Sur ses propres branches locales :** 100 % Git natif (idéal pour isoler un essai ou résoudre un conflit avant de pousser sur `main`).
- **Intégrer le travail d'un collègue (Bob → Alice) :**
  - ❌ Ne jamais utiliser le SHA local de Bob (propre à sa vue).
  - ✅ Passer par une branche distante :
    ```bash
    git fetch origin feat/bob
    git cherry-pick origin/feat/bob   # ou git merge / rebase origin/feat/bob
    ```
    Le proxy projette `feat/bob` dans l'espace de SHAs d'Alice (filtré à ses droits, avec le bon ancêtre commun sur `main`).

---

## 3. Gros fichiers (Phase 3 — hors MVP `skills`)

`josh-proxy` nu fait un `307 Redirect` direct vers GitHub sur `/info/lfs`, inutilisable quand les utilisateurs n'ont pas d'accès direct au repo GitHub privé.

En phase 3, le conteneur `git-acl` intercepte `/info/lfs/objects/batch` (ou des pointeurs S3 / Google Drive), vérifie que l'OID appartient à un chemin autorisé dans `Perm(HEAD, user)`, puis signe une **URL pré-signée courte durée (60 s)** vers le stockage objet.
