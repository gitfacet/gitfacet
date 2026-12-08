# Architecture technique — `git-acl` (Serverless)

## 1. Principes directeurs

| Contrainte | Décision d'architecture |
|---|---|
| **Architecture la plus simple possible** | **1 seul conteneur Docker serverless** (Google Cloud Run ou Fly.io scale-to-zero) embarquant la connexion OpenID Connect (OIDC, le protocole standard « Se connecter avec Google ») avec Google Workspace + Front-end Web + moteur `.permissions` + `josh-core`. |
| **1 seul repo GitHub, zéro DB, zéro cache persistant** | Tout (fichiers, `skills`, users, groupes, `.permissions`) vit dans un unique dépôt Git privé sur GitHub. **Zéro PostgreSQL, zéro Redis, zéro volume persistant à opérer.** |
| **100 % Git côté clients & agents** | Les employés et agents IA utilisent le vrai binaire `git` (`clone`, `pull`, `push`, `add`, `commit`, `worktree`, `stash`, `merge`, `rebase`, `cherry-pick`) sans fork ni plugin client. |
| **Upgrades & coûts maîtrisés** | Rolling deploy zéro coupure natif (Cloud Run / Fly) avec `/ready`, scale-to-zero = **0 € au repos**, zéro migration de schéma à gérer. |
| **MVP focalisé** | Écriture directe sur `main` + conflits Git en Phase 1 (comme Notion) ; Change Requests / PRs dans le front-end en Phase 2 ; gros fichiers (S3/Drive/LFS ACL) en Phase 3. |

---

## 2. Architecture globale (1 Docker Serverless devant GitHub)

```mermaid
flowchart LR
  subgraph Client["Poste local ou Sandbox éphémère"]
    GIT["git CLI standard<br/>(add, commit, worktree,<br/>stash, merge, rebase)"]
    WEB["Navigateur<br/>(Front-end Web embarqué)"]
  end

  subgraph Serverless["git-acl — 1 Docker Serverless (Cloud Run / Fly scale-to-zero)"]
    direction TB
    OIDC["1. Connexion OIDC<br/>avec Google Workspace (5 env vars)"]
    UI["Front-end Web<br/>Arbo · users · .permissions"]
    COMP["2. Compilateur ACL<br/>.org/ + **/.permissions<br/>→ birth_commit(u, path)"]
    PRE["3. pre-receive Guards<br/>read / write / admin<br/>inherit:false · retry main"]
    CORE["4. Moteur josh-core (Rust)<br/>apply() / unapply()<br/>:rev(&lt;=M:empty) · no-splice"]
    TMP["/tmp éphémère (RAM/NVMe)<br/>Chaud tant que l'instance vit<br/>Détruit au scale-to-zero"]
    OIDC --> COMP --> CORE
    OIDC --> PRE --> CORE
    OIDC --> UI --> PRE
    CORE -.- TMP
  end

  subgraph Truth["Unique source de vérité — 0 infra storage"]
    GH[("GitHub Private Monorepo<br/>Skills · Docs · Code<br/>.org/ · **/.permissions")]
    OBJ[("Phase 3 : S3 / Drive<br/>Pointeurs gros fichiers<br/>contrôlés par Perm(HEAD, u)")]
  end

  GIT <-->|"HTTPS Smart Git"| OIDC
  WEB <-->|"HTTPS"| OIDC
  CORE <-->|"Git Smart HTTP (token)"| GH
  OIDC -.->|"Phase 3"| OBJ
```

### Serverless pur & « zéro cache » : réalité technique et limites honnêtes

1. **Pourquoi Google Cloud Run / Fly.io Machines (et PAS AWS Lambda) :**
   - **AWS Lambda** impose un timeout HTTP API Gateway (29 s), un `/tmp` restreint et gère mal le streaming Git Smart HTTP long.
   - **Google Cloud Run** (ou **Fly.io scale-to-zero**) exécute directement le même conteneur Docker open source avec streaming HTTP natif, plusieurs Go de `/tmp` en RAM/NVMe, scale-to-zero (0 € au repos), et se trouve dans le même projet GCP que le client OIDC Google Workspace.
2. **Comment se comporte l'absence de cache externe :**
   - **Cold start** (1re requête après ~15 min d'inactivité) : le conteneur clone le miroir depuis GitHub dans `/tmp` et indexe les epochs `.permissions`.
     - Sur le périmètre MVP **`skills`** (dépôt visé < 200 Mo) : **< 5 secondes visées** (hypothèse à mesurer, voir le tableau de la Phase 0 dans [`roadmap.md`](roadmap.md)).
   - **Requêtes chaudes** (tant que l'instance Cloud Run reste active) : `/tmp` est déjà peuplé en mémoire/disque éphémère → `git fetch` incrémental depuis GitHub, réponse visée **< 500 ms**.
   - **Plafond à connaître :** au-delà d'environ **1 Go** ou **20 000 commits**, un cold start complet depuis zéro sur `/tmp` devient trop long (30 s–3 min). Le jour où un dépôt atteint cette taille, on active simplement une option de **snapshot GCS/S3 de `/tmp`** au démarrage/arrêt — **sans changer le protocole ni ajouter de base de données**.
3. **Upgrades de conteneur sans coupure :**
   - `gcloud run deploy` démarre la nouvelle révision, attend que `GET /ready` réponde `200 OK`, bascule 100 % du trafic sur elle, puis laisse finir les requêtes Git en cours sur l'ancienne (*graceful drain*). **Zéro coupure, rollback en 1 clic, zéro volume critique.**

---

## 3. Pourquoi Git natif seul ne suffit pas (et ce que Josh apporte)

Dans Git, l'identifiant d'un commit est le hash cryptographique de **tout l'arbre depuis `/`** et de son parent :

```text
commit_SHA = SHA1( root_tree_SHA + parent_SHA + author + committer + message )
```

Conséquence directe : **visibilité et identité sont couplées**.

| Approche | Historique filtré par ACL ? | Réversible (`git push`) ? | Client `git` standard ? | Zéro DB / Serverless ? |
|---|---|---|---|---|
| **Git natif (`sparse-checkout` / `--filter=blob:none`)** | Non (commits, messages et arbres globaux exposés ; `403` plante le client) | Oui | Oui | Oui |
| **`git filter-repo` / `git subtree`** | Oui (copie statique one-shot) | Non / fragile | Oui | Non |
| **Store custom Postgres + S3 + daemon** | Oui | Oui (daemon custom) | **Non** (les agents perdent `git`) | **Non** (Postgres requis) |
| **`git-acl` (1 Docker Serverless + `josh-core`)** | **Oui (à la volée)** | **Oui (`unapply` natif)** | **Oui (100 % `git`)** | **Oui (0 DB, 0 volume)** |

### Ce que `josh-core` (projet `josh-project/josh`) fournit déjà
1. **Filtrage incrémental à la volée :** projection d'un sous-ensemble de chemins en vrai graphe Git sans jamais altérer le repo maître.
2. **Réversibilité (`unapply`) :** inversion du filtre au `git push` pour réinjecter atomiquement les commits clients dans le monorepo sur GitHub.
3. **Coupure temporelle et contrôle de greffe :** opérateurs natifs `:rev(...)` et `:~(history="no-splice")[...]` (`no-splice` est couvert dans `josh-project/josh` par `tests/filter/history_no_splice.t` ; la forme `:rev(<=SHA:empty)` utilisée ici est une hypothèse non vérifiée, à valider par les tests de Phase 0 en cours d'écriture sous `tests/phase0/`).

### Ce que `git-acl` construit au-dessus de `josh-core`
1. **Connexion OIDC avec Google Workspace** + mappage identité → filtre forcé (aucun accès direct au repo GitHub privé ni choix libre du filtre URL).
2. **Compilateur `.org/groups/*.yaml` + `**/.permissions` → filtre Josh** (calcul des `birth_commit` par utilisateur).
3. **Garde-fous `pre-receive`** (rôles `read`/`write`/`admin`, protection des groupes, interdiction de supprimer un dossier contenant un enfant caché `inherit: false`, retry automatique sur `main`).
4. **Front-end Web embarqué** pour parcourir les fichiers, gérer les utilisateurs/groupes et éditer `.permissions` (commits directs sur `main` par les admins en Phase 1 ; Change Requests en Phase 2).

---

## 4. Modèle mathématique : Historique × Permissions

### La règle exacte de visibilité

À l'instant `HEAD` du repo maître, un utilisateur $u$ voit un chemin $p$ dans un commit passé $C$ **si et seulement s'il y a eu accès de manière continue depuis $C$ jusqu'à `HEAD`** :

$$\text{Visible}(C, u, \text{HEAD}) = \bigcap_{t = C}^{\text{HEAD}} \text{Perm}(t, u)$$

| Cas | Comportement | Effet sur l'historique local |
|---|---|---|
| **1. Commit normal** | Flux habituel sur les fichiers autorisés | **Fast-forward pur**, 0 réécriture |
| **2. Partage à `T10`** (Carole rejoint RH, ou doc juridique après 50 brouillons) | Le fichier apparaît dans son état à `T10` ; **zéro fuite des brouillons `< T10`** ni des fichiers supprimés avant `T10` | **Fast-forward pur**, `T1..T9` intacts |
| **3. Révocation à `T15`** | Le fichier disparaît du présent **et** de l'historique `T10..T15` | **Seul cas de réécriture locale** (`T10..T15` chez le seul utilisateur révoqué, jamais sur GitHub) |
| **4. Ré-accès à `T20`** (après retrait à `T15`) | Le fichier réapparaît à `T20` ; **zéro vue sur `T15..T19`** ni sur l'avant-révocation | **Fast-forward pur**, `T1..T19` intacts |

### Pourquoi ce calcul est rapide — l'astuce `birth_commit`

On n'évalue **jamais** les permissions sur chaque commit de contenu :
1. Le proxy parcourt uniquement les **epochs de permissions** $E_0, E_1, \dots, E_k$ (commits ayant modifié `.org/` ou un `**/.permissions`, < 1 % des commits).
2. Une marche arrière sur $E_k \dots E_0$ donne **`birth_commit(u, p)`** = premier commit du dernier intervalle d'accès continu jusqu'à `HEAD` (ou `None`).
3. Sur une branche linéaire `main` :
   $$p \in \text{Visible}(C, u, \text{HEAD}) \iff \text{birth\_commit}(u, p) \neq \text{None} \;\land\; C \ge \text{birth\_commit}(u, p)$$
4. Ce résultat se compile directement en filtre natif `josh-core` :
   ```josh
   :~(history="no-splice")[
     ::alice/,
     :rev(<=M2:empty)[::bob.md]
   ]
   ```

---

## 5. Trace complète : Alice, Bob, Carole et les SHAs

```mermaid
flowchart LR
  M1["M1 (1111)<br/>+ alice/doc.md<br/>+ bob.md<br/>(Alice voit alice/)"]
  M2["M2 (2222) — MIXTE<br/>edit alice/doc.md<br/>+ edit bob.md"]
  M3["M3 (3333) — PARTAGE<br/>bob/.permissions<br/>+ alice: read"]
  M4["M4 (4444)<br/>edit bob.md<br/>(par Bob)"]
  M5["M5 (5555)<br/>edit alice/doc.md<br/>(par Alice)"]
  M1 --> M2 --> M3 --> M4 --> M5
```

- **GitHub (maître) :** `M1 (1111) → M2 (2222) → M3 (3333) → M4 (4444) → M5 (5555)`
- **Alice (`history_on_grant: none`, défaut) :**
  `A1 (a1a1) → A2 (a2a2 : diff alice/doc.md seul) → A3 (a3a3 : bob.md apparaît) → A4 (a4a4) → A5 (a5a5)`
  - À `M3`, **`A1` et `A2` gardent exactement leurs SHAs** (`git pull` = fast-forward pur).
  - À une révocation `M6`, `A3..A5` sont remplacés sans `bob.md`, mais `A1` et `A2` restent intacts et les blobs inchangés de `alice/doc.md` gardent les mêmes SHAs.
- **Bob :** `B1 (b1b1) → B2 (b2b2) → B4 (b4b4)` (`M3` et `M5` totalement invisibles).
- **Carole :** `C1 (1111) → C2 (2222) → C3 (3333) → C4 (4444) → C5 (5555)`.

### Roundtrip SHA au `git push` d'Alice

```mermaid
sequenceDiagram
  participant Alice as Alice (git local)
  participant Proxy as git-acl (Docker serverless)
  participant GH as GitHub (monorepo maître)

  Note over Alice: HEAD local = A4 (a4a4…) ↔ M4 (4444…)
  Alice->>Alice: git commit (modifie alice/doc.md) → A5 (a5a5…)
  Alice->>Proxy: git push origin main (a4a4… → a5a5…)
  Proxy->>Proxy: pre-receive : vérifie write(alice, alice/doc.md) + garde-fous
  Proxy->>GH: fetch latest main (ex. M4bis sur bob.md)
  Note over Proxy: filter(M4bis, alice) == a4a4… (inchangé !)
  Proxy->>Proxy: unapply(A5 sur arbre complet de M4bis) → M5 (5555…)<br/>même auteur, date, message
  Proxy->>GH: push M5 (fast-forward sur M4bis)
  GH-->>Proxy: 200 OK
  Note over Proxy: filter(M5, alice) == a5a5… au bit près !
  Proxy-->>Alice: ok refs/heads/main (zéro REWRITE local)
```

- **SHA des blobs (fichiers) :** identiques partout (Alice, Carole, GitHub).
- **SHA des commits :** propres à chaque vue (`a5a5… ≠ 5555…`), mais 100 % valides et stables localement.
