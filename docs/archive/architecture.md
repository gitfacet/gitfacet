> **Document archivé le 9 décembre 2026 — ne fait plus foi.** Remplacé par [`docs/architecture-modules.md`](../architecture-modules.md) et les ADR [`docs/adr/`](../adr/README.md). Contredit les décisions actuelles : authentification « OIDC seulement » (le fournisseur `dev` existe pour le banc E2E, ADR-005), image publique sur GHCR (image privée, ADR-004), `JoshPool` multi-tenant (cible non construite). Index : [`docs/archive/README.md`](README.md).

# Architecture technique — `git-acl` / GitFacet

## 1. Principes directeurs

| Contrainte | Décision d'architecture |
|---|---|
| **1 seul binaire serveur (`server`)** | **1 seul binaire Rust** assemblant `gateway`, `auth` (OIDC pur), `upstream` (`WorkspaceResolver`), `core` et **`JoshPool`** (sous-processus `josh-proxy` durcis sur `127.0.0.1`). Même chemin de code en open source (`JOSH_POOL_MAX_WORKERS=1`) et en managé multi-tenant sur 1 service Railway (`JOSH_POOL_MAX_WORKERS=N`). |
| **1 dépôt GitHub privé par workspace** | Tout (fichiers, `skills`, users, groupes, `.org/`, `.permissions`) vit dans le dépôt Git privé du workspace. **Zéro DB en mode open source (mono-tenant)** ; Postgres uniquement dans le mode managé multi-tenant pour router `(workspace, org_id) → repo + installation GitHub App`. |
| **Authentification OIDC seulement** | Un seul moteur `OidcAuthenticator` (OIDC Discovery + JWKS + claim mapping déclaratif + presets `clerk`, `google`, `generic`), couplé à la découverte CLI **RFC 9728** (`GET /.well-known/oauth-protected-resource`). Aucun fournisseur `dev` sans vérification dans le binaire : en dev et tests E2E, utiliser un faux IdP OIDC local (`tests/idp/`). |
| **100 % Git côté clients & agents** | Les employés et agents IA utilisent le vrai binaire `git` (`clone`, `pull`, `push`, `add`, `commit`, `worktree`, `stash`, `merge`, `rebase`, `cherry-pick`) sans fork ni plugin client, avec une CLI optionnelle (`login` OIDC + `git credential helper` scopé par URL). |
| **Pipelines de livraison découplées** | Une image Docker générique multi-arch publiée sur GHCR ([issue #12](https://github.com/eltonio450/git-acl/issues/12)), consommée par digest par la pipeline propriétaire Clerk → 1 service Railway ([issue #13](https://github.com/eltonio450/git-acl/issues/13)) et la pipeline Google Workspace OIDC ([issue #14](https://github.com/eltonio450/git-acl/issues/14)). Rolling deploy zéro coupure avec `/ready`. |
| **MVP focalisé** | Écriture directe sur `main` + conflits Git en Phase 1 (comme Notion) ; Change Requests / PRs dans le front-end Web dédié en Phase 2 ; gros fichiers (S3/Drive/LFS ACL) en Phase 3. |

---

## 2. Architecture modulaire du serveur (`server`)

> **Schéma visuel complet (4 SVG, cycle de vie `JoshPool` et issues associées) :** [`docs/architecture-serveur.html`](architecture-serveur.html).  
> **Détail du calcul et des filtres Josh en deux passes :** [`docs/josh-filtres.html`](../josh-filtres.html).

Le **serveur (`server`)** désigne l'ensemble des composants déployés, assemblés par la couche HTTP d'entrée (`gateway`) autour de **4 modules** :

1. **`auth` (`OidcAuthenticator`)** — ni proxy Git, ni plugin dynamique `.so`/WASM, ni webhook custom : modèle **OAuth 2.0 Resource Server** (OIDC Discovery + JWKS + claim mapping déclaratif + presets `clerk`, `google`, `generic`). Renvoie une `Identity` typée (`human` | `agent_email` | `agent_id`) accompagnée des claims vérifiés (`org_id`, `hd`, `aud`), un refus `401` (`WWW-Authenticate: Basic`), ou `503` (sans `WWW-Authenticate` pour ne pas faire effacer un jeton valide côté `git`). Zéro accès au dépôt, aux `.permissions` ou à une DB.
2. **`upstream` (`WorkspaceResolver`)** — seule brique composable entre l'image open source et le service managé multi-tenant :
   - **`StaticWorkspaceResolver`** (open source, 0 DB) : lit le workspace unique `default` dans les variables d'environnement.
   - **`ClerkDbWorkspaceResolver`** (managé Railway) : vérifie `org_id` Clerk contre Postgres (`workspace → repo_url + github_app_installation_id`) et gère le cache RAM des tokens GitHub App.
3. **`core`** — lecture des droits en **deux passes épinglées sur le même `HEAD H`** (D35, D20), résolution des rôles (`.org/` + `**/.permissions`), compilation des filtres (`:rev` / `no-splice`, D28) et contrôle `pre-receive` avant écriture. Les droits fins restent toujours dans le dépôt Git, jamais en DB.
4. **`josh-proxy` via `JoshPool`** — lance paresseusement 1 sous-processus `josh-proxy` durci (`uploadpack.allow*SHA1InWant=false`, D3) et 1 dossier `<cache_dir>/<workspace_id>` sur port loopback dédié (`127.0.0.1:<port>`). En open source, `JOSH_POOL_MAX_WORKERS=1` ; en managé Railway, `JOSH_POOL_MAX_WORKERS=N`.

```mermaid
flowchart LR
  CLI["git + CLI gitfacet<br/>(RFC 9728)"] --> GW["gateway (HTTP Smart Git)<br/>no-store · Vary: Authorization"]
  GW --> AUTH["1. auth (OidcAuthenticator)<br/>JWT + JWKS → Identity + claims<br/>401 / 503 · 0 DB"]
  AUTH --> UP["2. upstream (WorkspaceResolver)<br/>Open source: env vars (0 DB)<br/>Managé Railway: Clerk org_id + Postgres"]
  UP --> CORE["3. core (ACL + Push)<br/>2 passes sur même HEAD H<br/>cache LRU (workspace_id, H)"]
  CORE --> POOL["4. JoshPool (127.0.0.1)<br/>1 josh-proxy durci / workspace_id<br/>N=1 open source · N=multi Railway"]
  POOL --> GH[("Dépôt(s) mère(s) GitHub<br/>main linéaire · ruleset D30")]
```

| Mode | `auth` | `upstream` (`WorkspaceResolver`) | `JoshPool` (`JOSH_POOL_MAX_WORKERS`) | Caches |
|---|---|---|---|---|
| **Open source** ([`#12`](https://github.com/eltonio450/git-acl/issues/12), [`#14`](https://github.com/eltonio450/git-acl/issues/14)) | `OidcAuthenticator` (Google, Okta, Entra, Keycloak…) | `StaticWorkspaceResolver` (1 repo par env vars, **0 DB**) | **`1`** worker durci sur `/tmp/josh/default` | Tout sur `default` |
| **Managé Railway** ([`#13`](https://github.com/eltonio450/git-acl/issues/13)) | Même `OidcAuthenticator` (Clerk JWKS + `org_id`) | `ClerkDbWorkspaceResolver` (Postgres + GitHub App tokens RAM) | **`N`** workers isolés sur volume `/cache/josh/<ws_id>` (idle kill 0 Mo RAM, éviction LRU &gt; 80 %, `repack --cruft` verrouillé par workspace) | Isolés par `workspace_id` (`core` sur `(ws_id, H)`) |

### Caching, cycle de vie `JoshPool` et isolation multi-tenant

- **Pourquoi 1 service Railway + `JoshPool` isolé (et jamais 1 `josh-proxy` partagé ni 1 machine par client) :**
  - **Pas de `josh-proxy` mutualisé :** `josh-proxy` range tous les dépôts dans un magasin Git unique (`/data/git/mirror` + `/data/git/overlay`) et échoue globalement au-delà de 32 fichiers `.pack` (~16 pushs, scénario 19). Un défaut ou un OOM impacterait tous les clients.
  - **Pas de machine dédiée par client dès le départ :** éviter le provisioning API, DNS/TLS par client et les cold starts complets après chaque scale-to-zero.
  - **1 service Railway + volume `/cache/josh` + `JoshPool` :** tuer le processus `josh-proxy` après ~10 min d'inactivité libère la RAM (**0 Mo**), tout en **conservant `/cache/josh/<workspace_id>` chaud sur disque** pour un redémarrage en ~50 ms et un `git fetch` incrémental.
- **Cycle de vie d'un worker (`workspace_id`) :** spawn paresseux sur `127.0.0.1:<port>` → exécution isolée avec entretien `git repack -d -n -l --cruft --no-write-bitmap-index` verrouillé par `workspace_id` dès 20 paquets → arrêt idle (~10 min, dossier conservé chaud) → éviction LRU disque par dossier si le volume dépasse 80 %.

| Cache | Clé d'isolation | Stockage &amp; éviction | Garantie de sécurité |
|---|---|---|---|
| **Josh (`mirror/`, `overlay/`)** | `workspace_id` | Volume disque (`<cache>/<ws_id>`) · arrêt process idle, éviction LRU &gt; 80 % | Aucun objet SHA ni plafond de 32 `.pack` partagés ; `allow*SHA1InWant=false` |
| **ACL `core`** | `(workspace_id, head_sha H)` | RAM · LRU borné (jamais de TTL temporel) | Aucun décalage entre droits et vue (`e2e-08`) ; aucune fuite inter-tenants |
| **JWKS `auth`** | `issuer` | RAM (~5 Ko) · rechargement sur `kid` inconnu | Clés publiques uniquement ; `503` sans `WWW-Authenticate` si l'IdP est injoignable |
| **Tokens `upstream`** | `workspace_id` / `installation_id` | RAM uniquement · TTL ~50 min | Jamais écrits sur disque, jamais loggués ni transmis au client |

Et côté HTTP, aucune réponse n'est mise en cache par un intermédiaire : `Cache-Control: no-store, private` et `Vary: Authorization`.

### Déploiement, pipelines de spécialisation et limites honnêtes

1. **Image générique + pipelines par digest :** le dépôt `eltonio450/git-acl` publie une unique image multi-arch (`#12`, `JOSH_POOL_MAX_WORKERS=1`, `0` secret). La pipeline propriétaire Clerk → Railway (`#13`) et la pipeline Google Workspace OIDC (`#14`) consomment cette même image par son digest `@sha256:...` sans forker le cœur open source.
2. **Pourquoi Cloud Run / Fly.io Machines / Railway (et PAS AWS Lambda) :**
   - **AWS Lambda** impose un timeout HTTP API Gateway (29 s), un `/tmp` restreint et gère mal le streaming Git Smart HTTP long.
   - **Cloud Run**, **Fly.io** et **Railway** exécutent le conteneur Docker avec streaming HTTP natif et un disque/RAM suffisant pour recevoir des pushs jusqu'aux limites de GitHub (fichier ≤ 100 Mio, push ≤ 2 Gio, décision D26 de [`design.md`](../../openspec/changes/mvp-phase-1/design.md)).
3. **Cold start vs chaud (mode mono-tenant éphémère sans volume) :**
   - **Cold start :** sur le périmètre MVP `skills` (< 200 Mo), démarrage à froid visé < 5 s et réponse à chaud < 500 ms (hypothèses à mesurer, [`roadmap.md`](roadmap.md)). Au-delà d'environ 1 Go ou 20 000 commits, un volume persistant (comme sur Railway) ou un snapshot GCS/S3 de `/tmp` évite le re-clone complet.
4. **Upgrades sans coupure :** la nouvelle révision répond `200 OK` sur `GET /ready` avant bascule du trafic et drainage des requêtes en cours.

---

## 3. Pourquoi Git natif seul ne suffit pas (et ce que Josh apporte)

Dans Git, l'identifiant d'un commit est le hash cryptographique de **tout l'arbre depuis `/`** et de son parent :

```text
commit_SHA = SHA1( root_tree_SHA + parent_SHA + author + committer + message )
```

Conséquence directe : **visibilité et identité sont couplées**.

| Approche | Historique filtré par ACL ? | Réversible (`git push`) ? | Client `git` standard ? | Architecture légère ? |
|---|---|---|---|---|
| **Git natif (`sparse-checkout` / `--filter=blob:none`)** | Non (commits, messages et arbres globaux exposés ; `403` plante le client) | Oui | Oui | Oui |
| **`git filter-repo` / `git subtree`** | Oui (copie statique one-shot) | Non / fragile | Oui | Non |
| **Store custom Postgres + S3 + daemon** | Oui | Oui (daemon custom) | **Non** (les agents perdent `git`) | **Non** |
| **`git-acl` (`server` + `josh-proxy`)** | **Oui (à la volée)** | **Oui (`unapply` natif)** | **Oui (100 % `git`)** | **Oui (0 DB en open source)** |

Comment la passerelle fabrique un filtre josh à partir des fichiers de droits, expliqué en cinq schémas : [`josh-filtres.html`](../josh-filtres.html).

### Ce que `josh-proxy` (projet `josh-project/josh`) fournit déjà
1. **Filtrage incrémental à la volée :** projection d'un sous-ensemble de chemins en vrai graphe Git sans jamais altérer le repo maître.
2. **Réversibilité (`unapply`) :** inversion du filtre au `git push` pour réinjecter atomiquement les commits clients dans le monorepo sur GitHub.
3. **Coupure temporelle et contrôle de greffe :** opérateurs natifs `:rev(...)` et `:~(history="no-splice")[...]`. La construction utilisée (section 4) est **vérifiée** par le banc `tests/phase0/` (josh-proxy `r26.08.28`) : rien d'antérieur à l'octroi n'est visible, un clone existant avance en rapide (scénario 06), le push fonctionne à travers la vue coupée (scénario 07), et les identifiants de commit restent les mêmes après un redémarrage à vide de josh (scénario 09). *(L'intégration directe de la bibliothèque `josh-core` reste une évolution ultérieure.)*

**Précautions de déploiement vérifiées (scénarios 06, 10, 12) :**
- josh-proxy tel que livré autorise à demander n'importe quel objet par son identifiant (réglages git `uploadpack.allowAnySHA1InWant`, `allowReachableSHA1InWant`, `allowTipSHA1InWant` forcés à vrai) : un fichier caché s'obtient alors à travers n'importe quelle vue, par exemple par quelqu'un qui y a eu accès un jour et connaît son identifiant. Les trois réglages doivent être remis à faux par variables d'environnement `GIT_CONFIG_*` dans chaque worker `JoshPool` (voir `permissions-spec.md` §4).
- josh ne doit jamais être joignable directement : il écoute uniquement sur `127.0.0.1` derrière `server` ; le filtre se choisit dans l'URL interne et seule la passerelle l'impose.
- Le filtre `:pin` ne doit pas être utilisé : il renvoie le dépôt complet, non filtré.

### Ce que `git-acl` construit au-dessus de `josh-proxy`
1. **Module `auth` OIDC pur + CLI :** `OidcAuthenticator` (OIDC Discovery + JWKS + claim mapping déclaratif, presets `clerk`/`google`/`generic`, aucun fournisseur `dev` sans vérification) + endpoint de découverte RFC 9728 (`GET /.well-known/oauth-protected-resource`) pour la CLI.
2. **Module `upstream` (`WorkspaceResolver`) :** `StaticWorkspaceResolver` (open source, 0 DB) ou `ClerkDbWorkspaceResolver` (managé Railway multi-tenant).
3. **Module `core` :** lecture des droits en deux passes épinglées sur le même `HEAD H` (D35, D20), compilateur `.org/` + `**/.permissions` → `birth_commit` + `:rev`/`no-splice` + déplacements D28, et contrôle `pre-receive` du push avant écriture sur l'adresse épinglée `@<H>` (car josh-proxy ignore en silence un push hors vue, scénario 05).
4. **Module `JoshPool` :** supervision de sous-processus `josh-proxy` durcis par `workspace_id`, arrêt idle à 0 Mo RAM, éviction LRU disque et entretien `repack --cruft` verrouillé par workspace.
5. **Site web produit & portail séparés (`stream:web`, [#11](https://github.com/eltonio450/git-acl/issues/11)) :** landing GitFacet, documentation CLI/self-hosting et onboarding vers la version managée, hors du binaire `server`.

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
