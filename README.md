# `git-acl` — Git × Notion (*Company-as-Code*)

> **Un seul dépôt GitHub standard comme unique source de vérité. Des permissions granulaires façon Notion/Drive stockées dans Git (`.permissions`). Et 100 % du vrai `git` côté employés et agents IA (`clone`, `pull`, `push`, `commit`, `add`, `worktree`, `stash`, `merge`, `rebase`, `cherry-pick`).**

---

## Le problème

Les agents IA (Claude Code, Codex, sandboxes éphémères) et les équipes travaillent naturellement sur **Git** : atomicité, historique complet, diffs, réversibilité (`revert`), gestion des conflits (`merge`/`rebase`), `stash`, `worktree`, commits partiels (`add -p`), gouvernance (PR/revues).

Mais Git natif **couple l'identité cryptographique de chaque commit au hash de l'arbre complet depuis `/`** :
- `sparse-checkout` / `--filter=blob:none` cachent des fichiers en local mais exposent tout l'historique et tous les messages de commit.
- `git filter-repo` / `git subtree` sont à sens unique et trop lents pour un usage quotidien.
- Multiplier des dizaines de dépôts Git casse l'arborescence unique et ne gère pas les sous-dossiers restreints (`hr/private/` dans `hr/`) ni les 200 espaces personnels.

À l'inverse, **Notion** et **Google Drive** offrent une arborescence unique avec partage granulaire par dossier, mais sans commits atomiques multi-fichiers, sans vrai diff/merge 3-voies, sans `worktree`/`stash` pour les agents, et avec une dérive fréquente des droits (« personne ne sait plus pourquoi X voit ce dossier »).

---

## La solution en un schéma

```mermaid
flowchart TB
  subgraph Clients["Clients & Agents — 100 % vrai git (aucun fork, aucun client spécial)"]
    A["Alice (Mac / Claude Code)<br/>Vue : alice/ + skills/"]
    B["Bob (Sandbox éphémère)<br/>Vue : bob.md + skills/"]
    C["Carole (Web UI / Mac)<br/>Vue : alice/ + bob.md + skills/"]
  end

  subgraph Proxy["git-acl-proxy (Stateless — Rust)"]
    AUTH["1. Auth SSO / OIDC<br/>Identité utilisateur"]
    PERM["2. Compilateur .permissions<br/>.org/groups/*.yaml + **/.permissions<br/>→ birth_commit(user, path)"]
    JOSH["3. Moteur josh-core<br/>Vues filtrées incrémentales + unapply()<br/>SHAs par vue + :rev() + no-splice"]
    GUARD["4. Garde-fous pre-receive<br/>read / write / admin · inherit:false<br/>push_mode: direct | pr · retry main"]
    CACHE[("Cache local jetable<br/>(Sled / ODB overlay)<br/>100 % reconstructible")]
    AUTH --> PERM --> JOSH
    JOSH <--> CACHE
    GUARD --> JOSH
  end

  subgraph Truth["Unique source de vérité — Zéro lock-in"]
    GH[("Dépôt GitHub privé unique<br/>Code · Skills · Docs · .org/ · .permissions<br/>Accès direct : Proxy (GitHub App) + Admins")]
  end

  A -->|"git clone / pull / push"| AUTH
  B -->|"git clone --depth=1 --filter=blob:none"| AUTH
  C -->|"git / Web UI"| AUTH
  A -.->|"git push"| GUARD
  JOSH <-->|"Git Smart HTTP (token App)"| GH
```

### Les 4 piliers du design

1. **Company-as-Code dans un seul repo GitHub :** le code, les `skills`, les docs, les groupes (`.org/groups/*.yaml`) et les droits (`**/.permissions`) vivent tous dans le même dépôt Git standard. **Aucune base PostgreSQL comme source de vérité** — le proxy est *semantically stateless* (son cache est jetable et reconstructible depuis GitHub).
2. **Moteur de vues réversibles (`josh-core`, Rust Foundation) :** chaque utilisateur reçoit une chaîne de SHAs de commits Git **100 % valides et cohérents**, projetée à la volée pour son périmètre. Au `git push`, `josh-core` inverse le filtre (`unapply`) pour réinjecter atomiquement le commit dans le repo GitHub avec roundtrip SHA bit-à-bit identique.
3. **Sémantique d'historique stricte et légère (`birth_commit`) :**
   - **Partage à `T10` :** le dossier apparaît à `T10` **sans exposer les brouillons `< T10`** (mode `no-splice` par défaut ; option `history_on_grant: full` disponible pour le code/skills). **Fast-forward pur, zéro réécriture.**
   - **Révocation à `T15` :** le dossier disparaît du présent **et** de l'historique local (`T10..T15`), **sans re-télécharger les 2 Go** des autres dossiers (les blobs inchangés gardent les mêmes SHAs, négociés par `have`).
   - **Ré-accès à `T20` :** réapparaît à `T20` en **fast-forward pur**, sans voir `T15..T19`.
4. **Gouvernance à l'échelle (inspirée Drive/Notion, auditée par Git) :** 3 rôles (`read`, `write`, `admin` — seul `admin` touche `.permissions`), coupure d'héritage (`inherit: false`), mode d'écriture par dossier (`push_mode: direct | pr`), et traçabilité instantanée (`explain <user> <path>`).

---

## Documentation & site interactif

| Ressource | Contenu |
|---|---|
| **[`site/index.html`](site/index.html)** | **Site web interactif autonome** (zéro dépendance, ouvrir directement dans un navigateur) : schémas SVG, **simulateur interactif de la timeline `M1..M7`** (Alice / Bob / Carole / GitHub Master, mode `none` vs `full`, SHAs et filtre Josh compilé en direct), explorateur du protocole commande par commande et feuille de route MVP. |
| **[`docs/architecture.md`](docs/architecture.md)** | Architecture système, modèle mathématique $\text{Visible}(C, u, \text{HEAD})$, optimisation `birth_commit`, exemples complets (`M1..M5` + commit mixte) et comparaison avec Git natif / Josh nu / Postgres+FUSE. |
| **[`docs/permissions-spec.md`](docs/permissions-spec.md)** | Spécification complète de `.org/groups/*.yaml` et `**/.permissions`, rôles, héritage, garde-fous `pre-receive` et compilation vers les filtres `josh-core`. |
| **[`docs/protocol.md`](docs/protocol.md)** | Spécification protocole commande par commande : `clone`, `add`, `commit`, `worktree`, `pull` (normal / partage / révocation), `push`, `merge`, `rebase`, `cherry-pick`, gestion des gros fichiers en phase 2. |
| **[`docs/roadmap.md`](docs/roadmap.md)** | Feuille de route MVP ciblant d'abord le périmètre **`skills`**, plan de PoC technique (validation `:rev` + `no-splice` + `unapply`) et phases suivantes. |
| **[`examples/company-repo/`](examples/company-repo/)** | Arborescence d'exemple complète d'un dépôt Company-as-Code (`.org/`, `skills/`, `hr/`, `hr/private/`, `users/`). |

---

## Ouvrir le site d'architecture en local

Aucune dépendance ni étape de build requise :

```bash
open site/index.html
# ou sous Linux :
xdg-open site/index.html
```
