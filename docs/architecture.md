# Architecture technique — `git-acl`

## 1. Principes directeurs

| Contrainte | Décision d'architecture |
|---|---|
| **100 % Git côté clients & agents** | Les utilisateurs et agents IA utilisent le vrai binaire `git` (`clone`, `pull`, `push`, `add`, `commit`, `worktree`, `stash`, `merge`, `rebase`, `cherry-pick`) sans fork ni plugin client. |
| **1 seul repo GitHub, zéro lock-in** | Tout (fichiers, `skills`, apps, groupes, `.permissions`) vit dans un unique dépôt Git privé sur GitHub. Si l'entreprise quitte `git-acl` demain, elle repart avec son repo Git standard intact. |
| **Zéro base de données de vérité** | Aucune permission n'est stockée dans PostgreSQL. Toute base locale (Sled, SQLite ou Postgres) sur le proxy n'est qu'un **cache jetable**, reconstructible intégralement depuis GitHub. |
| **Transferts légers** | `git pull` ne re-télécharge jamais tout le dépôt (même après un partage ou une révocation) ; les sandboxes éphémères clonent avec `--depth=1 --filter=blob:none`. |

---

## 2. Pourquoi Git natif seul ne suffit pas (et ce que Josh apporte)

Dans Git, l'identifiant d'un commit est le hash cryptographique de **tout l'arbre depuis `/`** et de son parent :

```text
commit_SHA = SHA1( root_tree_SHA + parent_SHA + author + committer + message )
```

Conséquence directe : **visibilité et identité sont couplées**.

| Approche | Historique filtré par ACL ? | Réversible (`git push`) ? | Client `git` standard ? | Source de vérité unique ? |
|---|---|---|---|---|
| **Git natif (`sparse-checkout` / `--filter=blob:none`)** | Non (commits, messages et arbres globaux exposés ; `403` fait planter le promisor fetch) | Oui | Oui | Oui |
| **`git filter-repo` / `git subtree`** | Oui (copie statique one-shot) | Non / très fragile | Oui | Non (dérive de copies) |
| **Multi-repo Git (1 repo par équipe/user)** | Partiel (impossible d'exclure `hr/private` dans `hr`, casse à 200 users) | Oui | Oui | Non (sprawl) |
| **Store custom Postgres + S3 + daemon** | Oui | Oui (via daemon custom) | **Non** (les agents perdent `git`) | Non (format propriétaire) |
| **`git-acl` (Proxy `.permissions` + `josh-core`)** | **Oui (à la volée + cache incrémental)** | **Oui (`unapply` natif)** | **Oui (100 % `git`)** | **Oui (1 repo GitHub)** |

### Ce que `josh-core` (Rust Foundation) fournit déjà
1. **Filtrage incrémental à la volée :** projection d'un sous-ensemble de chemins en vrai graphe Git sans jamais altérer le repo maître, avec cache persistant par sous-arbre.
2. **Réversibilité (`unapply`) :** inversion du filtre au `git push` pour réinjecter atomiquement les commits clients dans le monorepo, même si d'autres équipes ont commité ailleurs entre-temps.
3. **Coupure temporelle et contrôle de greffe :** opérateurs natifs `:rev(<=SHA:empty)` et `:~(history="no-splice")[...]` (vérifiés dans `josh-project/josh`: `tests/filter/history_no_splice.t` et `tests/filter/rev_squash.t`).
4. **Proxy HTTP Git *stateless* :** `josh-proxy` parle le protocole Smart HTTP standard ; le volume disque n'est qu'un cache de performance.

### Ce que `git-acl-proxy` construit au-dessus de `josh-core`
1. **Authentification SSO/OIDC** + mappage identité → filtre forcé (aucun accès direct au repo GitHub privé ni choix libre du filtre URL).
2. **Compilateur `.org/groups/*.yaml` + `**/.permissions` → filtre Josh** (calcul des `birth_commit` par utilisateur).
3. **Garde-fous `pre-receive`** (rôles `read`/`write`/`admin`, protection des groupes, interdiction de supprimer un dossier contenant un enfant caché `inherit: false`, `push_mode: direct | pr`, file de sérialisation/retry sur `main`).
4. *(Phase 2)* **Proxy gros fichiers / LFS / pointeurs S3-Drive** évalué contre la même fonction `Perm(HEAD, user)` (en remplacement du `307 Redirect` brut de `josh-proxy` sur `/info/lfs`).

---

## 3. Architecture globale des composants

```mermaid
flowchart LR
  subgraph Client["Poste local ou Sandbox éphémère"]
    GIT["git CLI standard<br/>(add, commit, worktree,<br/>stash, merge, rebase)"]
    HOOK["Hook léger optionnel<br/>(GC post-révocation sur poste durable)"]
    GIT --- HOOK
  end

  subgraph Gateway["git-acl-proxy (Rust)"]
    direction TB
    OIDC["Auth Gateway<br/>OIDC / JWT / PAT court"]
    EPOCH["Index des Epochs<br/>Commits touchant .permissions<br/>ou .org/groups/*.yaml"]
    COMP["Compilateur de filtre<br/>birth_commit(u, path)<br/>→ expression josh-core"]
    PRE["pre-receive Validator<br/>ACLs écriture · inherit:false<br/>push_mode · retry main"]
    CORE["josh-core Engine<br/>apply() / unapply()<br/>cache compositionnel"]
    OIDC --> COMP
    EPOCH --> COMP --> CORE
    OIDC --> PRE --> CORE
  end

  subgraph Storage["Stockage & Source de vérité"]
    GH[("GitHub Private Monorepo<br/>Source de vérité unique")]
    SLED[("Cache local / Volume<br/>ODB miroir + overlay + index epochs<br/>(100 % jetable)")]
    OBJ[("Phase 2 : S3 / Drive<br/>Pointeurs gros fichiers<br/>contrôlés par Perm(HEAD, u)")]
  end

  GIT <-->|"HTTPS Smart Git"| OIDC
  CORE <--> SLED
  CORE <-->|"GitHub App Token"| GH
  OIDC -.->|"Phase 2 : /info/lfs ou /blobs"| OBJ
```

---

## 4. Modèle mathématique : Historique × Permissions

### La règle exacte de visibilité

À l'instant `HEAD` du repo maître, un utilisateur $u$ voit un chemin $p$ dans un commit passé $C$ **si et seulement s'il y a eu accès de manière continue depuis $C$ jusqu'à `HEAD`** :

$$\text{Visible}(C, u, \text{HEAD}) = \bigcap_{t = C}^{\text{HEAD}} \text{Perm}(t, u)$$

Cette seule règle satisfait simultanément les **4 propriétés produit** :

| Cas | Comportement | Effet sur l'historique local |
|---|---|---|
| **1. Commit normal** | Flux habituel sur les fichiers autorisés | **Fast-forward pur**, 0 réécriture |
| **2. Partage à `T10`** (ex. Carole rejoint RH, ou doc juridique après 50 brouillons) | Le fichier apparaît dans son état à `T10` ; **zéro fuite des brouillons `< T10`** ni des fichiers supprimés avant `T10` | **Fast-forward pur**, `T1..T9` intacts |
| **3. Révocation à `T15`** | Le fichier disparaît du présent **et** de l'historique `T10..T15` | **Seul cas de réécriture locale** (`T10..T15` chez le seul utilisateur révoqué, jamais sur GitHub) |
| **4. Ré-accès à `T20`** (après retrait à `T15`) | Le fichier réapparaît à `T20` ; **zéro vue sur `T15..T19`** ni sur l'avant-révocation | **Fast-forward pur**, `T1..T19` intacts |

### Pourquoi ce calcul est rapide — l'astuce `birth_commit`

On n'évalue **jamais** les permissions sur les 100 000 commits de contenu :
1. Le proxy maintient en cache la liste des **epochs de permissions** $E_0, E_1, \dots, E_k$ : uniquement les commits qui ont modifié `.org/groups/*.yaml`, `.org/admins.yaml` ou un fichier `**/.permissions` (< 1 % des commits).
2. Pour un utilisateur $u$ et chaque chemin $p$ autorisé à `HEAD`, une simple marche arrière sur $E_k \dots E_0$ (quelques microsecondes) donne :
   - **`birth_commit(u, p)`** = premier commit du dernier intervalle d'accès continu jusqu'à `HEAD` (ou `None` si pas accès à `HEAD`).
3. Sur une branche linéaire `main`, la formule d'intersection est **strictement équivalente** à :
   $$p \in \text{Visible}(C, u, \text{HEAD}) \iff \text{birth\_commit}(u, p) \neq \text{None} \;\land\; C \ge \text{birth\_commit}(u, p)$$
4. Ce résultat se compile directement en une expression native `josh-core` :
   ```josh
   :~(history="no-splice")[
     ::alice/,
     :rev(<=M2:empty)[::bob.md]
   ]
   ```
   *(Pour les dossiers de code/skills où l'on souhaite explicitement le `git blame` antérieur au partage, `history_on_grant: full` dans `.permissions` omet la coupure `:rev` et le flag `no-splice` pour utiliser la greffe en merge commit native de Josh.)*

---

## 5. Trace complète : Alice, Bob, Carole et les SHAs

### Scénario de référence (`M1..M5` sur GitHub, avec commit mixte `M2`)

```mermaid
flowchart LR
  M1["M1 (1111)<br/>+ alice/doc.md<br/>+ bob.md<br/>(Alice voit alice/)"]
  M2["M2 (2222) — MIXTE<br/>edit alice/doc.md<br/>+ edit bob.md"]
  M3["M3 (3333) — PARTAGE<br/>bob/.permissions<br/>+ alice: read"]
  M4["M4 (4444)<br/>edit bob.md<br/>(par Bob)"]
  M5["M5 (5555)<br/>edit alice/doc.md<br/>(par Alice)"]
  M1 --> M2 --> M3 --> M4 --> M5
```

### Ce que chaque vue contient après `git pull`

- **GitHub (maître) :** `M1 (1111) → M2 (2222) → M3 (3333) → M4 (4444) → M5 (5555)`
- **Alice (`history_on_grant: none`, défaut) :**
  ```text
  A1 (a1a1) ──▶ A2 (a2a2 : diff alice/doc.md seul) ──▶ A3 (a3a3 : bob.md apparaît) ──▶ A4 (a4a4) ──▶ A5 (a5a5)
  ```
  - À `M3`, `birth_commit(alice, bob.md) = M3` : **`A1` et `A2` gardent exactement leurs SHAs `a1a1` et `a2a2`**. `git pull` est un **fast-forward pur** `a2a2 → a3a3`.
  - Si `bob.md` est **révoqué** à `M6`, `birth_commit(alice, bob.md)` repasse à `None` : `A3..A5` sont remplacés (sans `bob.md`), mais **`A1` et `A2` ne changent toujours pas**, et les blobs inchangés de `alice/doc.md` gardent les mêmes SHAs (zéro re-téléchargement des données).
- **Bob (accès à `bob.md` seul depuis `M1`) :**
  ```text
  B1 (b1b1) ──▶ B2 (b2b2 : diff bob.md seul) ──▶ B4 (b4b4)
  ```
  - `M3` et `M5` n'existent même pas dans son `git log` (il ne sait pas qu'Alice existe ni qu'elle a commité).
- **Carole (accès à tout depuis `M1`) :**
  ```text
  C1 (1111) ──▶ C2 (2222) ──▶ C3 (3333) ──▶ C4 (4444) ──▶ C5 (5555)
  ```

### Roundtrip SHA au `git push` d'Alice

```mermaid
sequenceDiagram
  participant Alice as Alice (git local)
  participant Proxy as git-acl-proxy (josh-core)
  participant GH as GitHub (monorepo maître)

  Note over Alice: HEAD local = A5 (a5a5…) ↔ M5 (5555…)
  Alice->>Alice: git commit (modifie alice/doc.md) → A6 (a6a6…)
  Alice->>Proxy: git push origin main (a5a5… → a6a6…)
  Proxy->>Proxy: pre-receive : vérifie write(alice, alice/doc.md) + garde-fous
  Proxy->>GH: fetch latest main (ex. M5bis sur bob.md)
  Note over Proxy: filter(M5bis, alice) == a5a5… (inchangé !)
  Proxy->>Proxy: unapply(A6 sur arbre complet de M5bis) → M6 (6666…)<br/>même auteur, date, message
  Proxy->>GH: push M6 (fast-forward sur M5bis)
  GH-->>Proxy: 200 OK
  Note over Proxy: Vérification roundtrip :<br/>filter(M6, alice) == a6a6… au bit près !
  Proxy-->>Alice: ok refs/heads/main (zéro REWRITE local)
```

- **SHA des fichiers (blobs) :** identiques partout (Alice, Carole, GitHub) → déduplication et `have` Git efficaces.
- **SHA des commits :** propres à chaque vue (`a5a5… ≠ 5555…`), mais **100 % stables et cohérents** pour le client Git local.
