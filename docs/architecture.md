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

## 1 bis. Architecture modulaire du serveur : OIDC, `WorkspaceResolver` et `JoshPool`

> **Schéma visuel complet (4 SVG, cycle de vie `JoshPool` et issues associées) :** [`docs/architecture-serveur.html`](architecture-serveur.html).

Le serveur (`server`) est un **unique binaire Rust** découpé en **4 modules** assemblés par `gateway` :

```mermaid
flowchart LR
  CLI["git + CLI gitfacet<br/>(RFC 9728)"] --> GW["gateway (HTTP Smart Git)<br/>no-store · Vary: Authorization"]
  GW --> AUTH["1. auth (OidcAuthenticator)<br/>JWT + JWKS → Identity + claims<br/>401 / 503 · 0 DB"]
  AUTH --> UP["2. upstream (WorkspaceResolver)<br/>Open source: env vars (0 DB)<br/>Managé Railway: Clerk org_id + Postgres"]
  UP --> CORE["3. core (ACL + Push)<br/>2 passes sur même HEAD H<br/>cache LRU (workspace_id, H)"]
  CORE --> POOL["4. JoshPool (127.0.0.1)<br/>1 josh-proxy durci / workspace_id<br/>N=1 open source · N=multi Railway"]
  POOL --> GH[("Dépôt(s) mère(s) GitHub")]
```

| Mode | `auth` | `upstream` (`WorkspaceResolver`) | `JoshPool` (`JOSH_POOL_MAX_WORKERS`) | Caches |
|---|---|---|---|---|
| **Open source** (`#12`, `#14`) | `OidcAuthenticator` (Google, Okta, Entra, Keycloak…) | `StaticWorkspaceResolver` (1 repo par env vars, **0 DB**) | **`1`** worker durci sur `/tmp/josh/default` | Tout sur `default` |
| **Managé Railway** (`#13`) | Même `OidcAuthenticator` (Clerk JWKS + `org_id`) | `ClerkDbWorkspaceResolver` (Postgres + GitHub App tokens RAM) | **`N`** workers isolés sur volume `/cache/josh/<ws_id>` (idle kill 0 Mo RAM, éviction LRU &gt; 80 %, `repack --cruft` verrouillé par workspace) | Isolés par `workspace_id` (`core` sur `(ws_id, H)`) |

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
    PRE["3. Contrôle du push<br/>(reçu par git-acl, avant josh)<br/>read / write / admin<br/>inherit:false · retry main"]
    CORE["4. Moteur josh-core (Rust)<br/>apply() / unapply()<br/>:rev(&lt;G:…,_:…) · no-splice"]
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
   - **Seuil de performance à connaître** (hypothèse à mesurer, pas une limite imposée aux utilisateurs : celles-ci sont les limites de GitHub, décision D26 de [`design.md`](../openspec/changes/mvp-phase-1/design.md)) : au-delà d'environ **1 Go** ou **20 000 commits**, un cold start complet depuis zéro sur `/tmp` devient trop long (30 s–3 min). Le jour où un dépôt atteint cette taille, on active simplement une option de **snapshot GCS/S3 de `/tmp`** au démarrage/arrêt — **sans changer le protocole ni ajouter de base de données**.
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

Comment la passerelle fabrique un filtre josh à partir des fichiers de droits, expliqué en cinq schémas : [`josh-filtres.html`](josh-filtres.html).

### Ce que `josh-core` (projet `josh-project/josh`) fournit déjà
1. **Filtrage incrémental à la volée :** projection d'un sous-ensemble de chemins en vrai graphe Git sans jamais altérer le repo maître.
2. **Réversibilité (`unapply`) :** inversion du filtre au `git push` pour réinjecter atomiquement les commits clients dans le monorepo sur GitHub.
3. **Coupure temporelle et contrôle de greffe :** opérateurs natifs `:rev(...)` et `:~(history="no-splice")[...]`. La construction utilisée (section 4) est **vérifiée** par le banc `tests/phase0/` (josh-proxy `r26.08.28`) : rien d'antérieur à l'octroi n'est visible, un clone existant avance en rapide (scénario 06), le push fonctionne à travers la vue coupée (scénario 07), et les identifiants de commit restent les mêmes après un redémarrage à vide de josh (scénario 09).

**Précautions de déploiement vérifiées (scénarios 06, 10, 12) :**
- josh-proxy tel que livré autorise à demander n'importe quel objet par son identifiant (réglages git `uploadpack.allowAnySHA1InWant`, `allowReachableSHA1InWant`, `allowTipSHA1InWant` forcés à vrai) : un fichier caché s'obtient alors à travers n'importe quelle vue, par exemple par quelqu'un qui y a eu accès un jour et connaît son identifiant. Les trois réglages doivent être remis à faux par variables d'environnement `GIT_CONFIG_*` (voir `permissions-spec.md` §4).
- josh ne doit jamais être joignable directement : le filtre se choisit dans l'URL, seule la passerelle doit pouvoir l'imposer.
- Le filtre `:pin` ne doit pas être utilisé : il renvoie le dépôt complet, non filtré.

### Ce que `git-acl` construit au-dessus de `josh-core`
1. **Connexion OIDC avec Google Workspace** + mappage identité → filtre forcé (aucun accès direct au repo GitHub privé ni choix libre du filtre URL). Au MVP, l'identité est une brique interchangeable que la passerelle interroge à chaque requête (« qui a fait cette requête ? ») : fournisseur `oidc` (Google Workspace) par défaut, fournisseur `dev` pour le développement local, et une CLI qui fournit le jeton à `git` (échange du 9/12/2026 ; [`design.md`](../openspec/changes/mvp-phase-1/design.md), section 3).
2. **Compilateur `.org/groups/*.yaml` + `**/.permissions` → filtre Josh** (calcul des `birth_commit` par utilisateur).
3. **Contrôle du push avant écriture** (rôles `read`/`write`/`admin`, protection des groupes, interdiction de supprimer un dossier contenant un enfant caché `inherit: false`, retry automatique sur `main`). josh-proxy n'en fournit pas : un push vers un chemin hors de la vue est **ignoré en silence** (le client voit un push réussi et son clone diverge, scénario 05). La passerelle doit donc recevoir le push elle-même, le contrôler, puis le transmettre à josh ; ce montage reste à construire.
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
| **3. Révocation à `T15`** | Le fichier disparaît du présent **et** de l'historique `T10..T15` | **Réécriture locale** (`T10..T15` chez le seul utilisateur révoqué, jamais sur GitHub) ; même effet quand un dossier est restreint ou un fichier déplacé vers un dossier fermé, chez chacun de leurs anciens lecteurs |
| **4. Ré-accès à `T20`** (après retrait à `T15`) | Le fichier réapparaît à `T20` ; **zéro vue sur `T15..T19`** ni sur l'avant-révocation | **Fast-forward pur**, `T1..T19` intacts |

### Pourquoi ce calcul est rapide — l'astuce `birth_commit`

On n'évalue **jamais** les permissions sur chaque commit de contenu :
1. Le proxy parcourt uniquement les **epochs de permissions** $E_0, E_1, \dots, E_k$ (commits ayant modifié `.org/` ou un `**/.permissions`, < 1 % des commits).
2. Une marche arrière sur $E_k \dots E_0$ donne **`birth_commit(u, p)`** = premier commit du dernier intervalle d'accès continu jusqu'à `HEAD` (ou `None`).
3. Sur une branche linéaire `main` :
   $$p \in \text{Visible}(C, u, \text{HEAD}) \iff \text{birth\_commit}(u, p) \neq \text{None} \;\land\; C \ge \text{birth\_commit}(u, p)$$
4. Ce résultat se compile directement en filtre natif `josh-core` (exemple : Alice voit `alice/` depuis toujours et reçoit `bob.md` au commit `M3`) :
   ```josh
   :~(history="no-splice")[:rev(<M3:[::alice/],_:[::alice/,::bob.md])]
   ```
   `M3` s'écrit avec son identifiant complet de 40 caractères. La première règle qui correspond l'emporte (`<M3` : les commits antérieurs à `M3` ; `_` : tous les autres), chaque période porte son filtre **complet**, et `:rev` doit rester au premier niveau, jamais dans une composition `:[...]` (sinon josh renvoie un dépôt vide). Deux octrois successifs s'écrivent `:rev(<G1:[F0],<G2:[F1],_:[F2])`. Sans `no-splice`, josh greffe l'historique antérieur du chemin et le fait fuir (scénario 06).
5. **Limite : historique linéaire seulement.** Une branche commencée avant l'octroi et fusionnée après fait apparaître son contenu antérieur à l'octroi, messages compris (scénario 06, variante consignée). La coupure n'est sûre que si `main` reste linéaire pour les chemins concernés. Une autre branche créée avant l'octroi et **non fusionnée** y échappe aussi : josh sert toutes les branches à travers une vue, et celle-ci montre son contenu antérieur à l'octroi (scénario 16). D'où une seule branche servie, `main`.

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
  Proxy->>Proxy: contrôle du push (par la passerelle, avant josh) : vérifie write(alice, alice/doc.md) + garde-fous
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
