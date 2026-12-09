# `git-acl` — Git × Notion (*Company-as-Code*, Serverless)

> **L'architecture la plus simple possible : 1 seul dépôt GitHub privé (unique source de vérité), 1 seul conteneur Docker serverless sans base de données ni cache persistant (Google Cloud Run / Fly scale-to-zero), des permissions dans Git (`.permissions`), et 100 % du vrai `git` côté employés et agents IA.**

---

## Le problème

Les agents IA (Claude Code, Codex, sandboxes éphémères) et les équipes travaillent naturellement sur **Git** : atomicité, historique complet, diffs, réversibilité (`revert`), gestion des conflits (`merge`/`rebase`), `stash`, `worktree`, commits partiels (`add -p`).

Mais Git natif **couple l'identité cryptographique de chaque commit au hash de l'arbre complet depuis `/`** :
- `sparse-checkout` / `--filter=blob:none` cachent des fichiers en local mais exposent tout l'historique et tous les messages de commit.
- `git filter-repo` / `git subtree` sont à sens unique et trop lents pour un usage quotidien.
- Multiplier des dizaines de dépôts Git casse l'arborescence unique et ne gère pas les sous-dossiers restreints (`hr/private/` dans `hr/`) ni les 200 espaces personnels.

À l'inverse, **Notion** et **Google Drive** offrent une arborescence unique avec partage granulaire par dossier, mais sans commits atomiques multi-fichiers, sans vrai diff/merge 3-voies, sans `worktree`/`stash` pour les agents, et avec une dérive fréquente des droits (« personne ne sait plus pourquoi X voit ce dossier »).

---

## La solution en un schéma (100 % serverless, 0 DB, 0 volume)

```mermaid
flowchart TB
  subgraph Clients["Clients & Agents — 100 % vrai git (aucun fork, aucun client spécial)"]
    A["Alice (Mac / Claude Code)<br/>Vue : alice/ + skills/"]
    B["Bob (Sandbox éphémère)<br/>Vue : bob.md + skills/"]
    C["Carole (Web UI / Mac)<br/>Vue : alice/ + bob.md + skills/"]
  end

  subgraph Serverless["1 Docker Serverless (Cloud Run / Fly scale-to-zero) · 0 DB · 0 volume"]
    AUTH["1. Connexion OpenID Connect (OIDC) avec Google Workspace<br/>(protocole standard « Se connecter avec Google »)<br/>5 variables d'env · identité utilisateur"]
    PERM["2. Compilateur .permissions<br/>.org/groups/*.yaml + **/.permissions<br/>→ birth_commit(user, path)"]
    JOSH["3. Moteur josh-core<br/>Vues filtrées réversibles + unapply()<br/>SHAs par vue + :rev() + no-splice"]
    GUARD["4. Contrôle du push par la passerelle<br/>read / write / admin · inherit:false<br/>retry automatique sur main"]
    UI["5. Front-end Web embarqué<br/>Arborescence · gestion users/droits<br/>(direct sur main en Phase 1 · PRs en Phase 2)"]
    TMP["/tmp éphémère en RAM/disque<br/>(uniquement le temps de vie de l'instance,<br/>0 € au repos, 0 cache externe à opérer)"]
    AUTH --> PERM --> JOSH
    GUARD --> JOSH
    AUTH --> UI --> GUARD
    JOSH -.- TMP
  end

  subgraph Truth["Unique source de vérité — Zéro lock-in"]
    GH[("Dépôt GitHub privé unique<br/>Code · Skills · Docs · .org/ · .permissions<br/>Écriture sur main : passerelle seule (règle de branche)")]
  end

  A -->|"git clone / pull / push"| AUTH
  B -->|"git clone --depth=1"| AUTH
  C -->|"HTTPS (git ou navigateur)"| AUTH
  A -.->|"git push"| GUARD
  JOSH <-->|"Git Smart HTTP"| GH
```

### Déploiement en 5 variables d'environnement

```bash
# Un seul conteneur Docker open source — zéro Postgres, zéro Redis, zéro volume persistant
GITHUB_REPO=https://github.com/my-company/company-brain.git
GITHUB_TOKEN=ghp_... # ou GitHub App
GOOGLE_CLIENT_ID=...apps.googleusercontent.com
GOOGLE_CLIENT_SECRET=...
ORG_DOMAIN=my-company.com
```

- **Identité (MVP, échange du 9/12/2026) :** brique interchangeable interrogée à chaque requête ; fournisseur `oidc` (Google Workspace) par défaut, fournisseur `dev` (le mot de passe est l'identifiant) pour le développement local seulement, choisi par `IDENTITY_PROVIDER` ; une CLI fournit le jeton à `git`. **Attention, `dev`** : n'importe qui peut y prendre n'importe quelle identité, super-admin compris ; ne jamais l'exposer à un réseau non maîtrisé ni le brancher sur un dépôt qui contient des données réelles. Noms `IDENTITY_PROVIDER` et `dev` proposés, à confirmer. Variables exactes du MVP : [`design.md`](openspec/changes/mvp-phase-1/design.md).
- **Upgrades 0 coupure natifs :** `gcloud run deploy` (ou `fly deploy`) démarre la nouvelle révision, bascule le trafic automatiquement dès que `/ready` répond `200`, puis draine l'ancienne.
- **0 € au repos :** scale-to-zero natif sur Cloud Run / Fly Machines.
- **Borne honnête du mode « zéro cache persistant » :** idéal pour le MVP **`skills`** (dépôt visé < 200 Mo, démarrage à froid visé < 5 s, réponse à chaud visée < 500 ms : hypothèses à mesurer, voir le tableau de la Phase 0 dans [`docs/roadmap.md`](docs/roadmap.md)). Au-delà d'environ 1 Go ou 20 000 commits, on peut brancher un snapshot GCS/S3 optionnel de `/tmp` sans changer une ligne du protocole. Ces seuils ne limitent pas les utilisateurs : les seules limites imposées sont celles de GitHub (fichier de 100 Mio et push de 2 Gio au plus), décision D26 de [`design.md`](openspec/changes/mvp-phase-1/design.md).

---

### Les 4 piliers du design

1. **Company-as-Code dans un seul repo GitHub :** les fichiers, `skills`, users, groupes (`.org/groups/*.yaml`) et droits (`**/.permissions`) vivent tous dans le même dépôt Git privé. **Zéro PostgreSQL, zéro cache externe.**
2. **Moteur de vues réversibles (`josh-core`, projet [`josh-project/josh`](https://github.com/josh-project/josh)) :** chaque utilisateur reçoit une chaîne de SHAs de commits Git **100 % valides**, projetée à la volée. Au `git push`, `josh-core` inverse le filtre (`unapply`) pour réinjecter atomiquement le commit sur GitHub avec roundtrip SHA bit-à-bit identique.
3. **Sémantique d'historique stricte (`birth_commit`) :**
   - **Partage à `T10` :** le dossier apparaît à `T10` **sans exposer les brouillons `< T10`** (grâce à l'option `no-splice` de josh, à demander explicitement dans chaque filtre : par défaut, josh greffe l'historique antérieur du dossier et le fait fuir ; option `history_on_grant: full` pour le code, prévue en Phase 3). **Fast-forward pur, zéro réécriture.**
   - **Révocation à `T15` :** le dossier disparaît du présent **et** de l'historique local (`T10..T15`), **sans re-télécharger les blobs inchangés** des autres dossiers.
   - **Ré-accès à `T20` :** réapparaît à `T20` en **fast-forward pur**, sans voir `T15..T19`.
4. **MVP ultra-focalisé :** écriture directe sur `main` + résolution de conflits Git en Phase 1 (comme Notion) ; Change Requests / PRs dans le front-end en Phase 2 ; gros fichiers (LFS / S3 / Drive sous ACL) en Phase 3.

---

## Documentation & site interactif

| Ressource | Contenu |
|---|---|
| **[`site/index.html`](site/index.html)** | **Site web interactif autonome** (zéro dépendance, ouvrir directement dans un navigateur) : schémas SVG, **simulateur interactif `M1..M7`** (Alice / Bob / Carole / GitHub Maître, mode `none` vs `full`, SHAs et filtre Josh compilé en direct), testeur `explain`, protocole commande par commande et roadmap serverless. Illustratif seulement : le site est resté au format `.permissions` v1 (sans `files:`), et c'est [`docs/permissions-spec.md`](docs/permissions-spec.md) qui fait foi pour le format, sauf sur le périmètre du MVP où `openspec/` prime (voir plus bas). |
| **[`docs/architecture.md`](docs/architecture.md)** | Architecture serverless (Cloud Run / Fly vs AWS Lambda, `/tmp` éphémère, upgrades zéro coupure), modèle mathématique $\text{Visible}(C, u, \text{HEAD})$, optimisation `birth_commit`, trace `M1..M5`. |
| **[`docs/permissions-spec.md`](docs/permissions-spec.md)** | Spécification complète de `.org/admins.yaml`, `.org/groups/*.yaml` et `**/.permissions`, rôles `read`/`write`/`admin`, **surcharges par fichier (`files:`, format v2)**, algorithme de résolution, garde-fous du push et compilation `josh-core`. Schéma : [`docs/permissions.schema.json`](docs/permissions.schema.json). |
| **[`docs/protocol.md`](docs/protocol.md)** | Spécification protocole commande par commande : `clone`, `add`, `commit`, `worktree`, `pull` (normal / partage / révocation), `push`, `merge`, `rebase`, `cherry-pick`, et gros fichiers en phase 3. |
| **[`docs/roadmap.md`](docs/roadmap.md)** | Feuille de route MVP serverless sur le périmètre **`skills`**, PoC Phase 0 (validation cold start + `:rev`/`no-splice`/`unapply`) puis Phase 1 (MVP), Phase 2 (Change Requests UI) et Phase 3 (gros fichiers). |
| **[`docs/decisions-a-trancher.md`](docs/decisions-a-trancher.md)** | **Points ouverts à trancher (sync 9 déc.)** : revue sécurité/architecture suite à la PR #1 (`files:`, `push_mode`, `web/` vs 1 Docker, hygiène repo, Go Phase 0). |
| **[`tests/`](tests/)** | Bancs de test : hypothèses josh sur un vrai josh-proxy (`tests/phase0/`) et vérification des jetons d'identité face à un faux fournisseur (`tests/idp/`). Commande unique : `tests/run.sh`. |
| **[`openspec/`](openspec/)** | La proposition `openspec/changes/mvp-phase-1/` définit le périmètre du MVP ; en cas d'écart sur le MVP, elle prime sur `docs/`, qui décrivent la vision des phases 1 à 3. |
| **[`etdej/git-acl-demo`](https://github.com/etdej/git-acl-demo)** | Dépôt public de test « Company Brain » (entreprise fictive Acme), ex-dossier `brain/` : skill `company-brain/`, `rh/` (politique RH, grille de salaires restreinte par fichier), `dev/` (ADR), `direction/` (dossier caché + fichier partagé seul), `users/`, `.org/` et `.permissions` v2. |
| **[`web/`](web/)** | Explorateur de l'arborescence et des permissions de `etdej/git-acl-demo`, déployé sur Vercel ([git-acl-web.vercel.app](https://git-acl-web.vercel.app)). |
| **[`examples/company-repo/`](examples/company-repo/)** | Arborescence exemple complète d'un dépôt Company-as-Code (`.org/`, `skills/`, `hr/`, `hr/private/`, `users/`). |

---

## Ouvrir le site d'architecture en local

```bash
open site/index.html
# ou sous Linux :
xdg-open site/index.html
```
