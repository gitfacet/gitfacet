# `git-acl` / GitFacet — Git × Notion (*Company-as-Code*)

> **Un seul binaire serveur (`server`) devant GitHub, assemblant 4 modules : `auth` (OIDC uniquement + découverte CLI RFC 9728), `upstream` (`WorkspaceResolver`), `core` (droits `.permissions` + contrôle push) et `JoshPool` (`josh-proxy` durci, `max_workers=1` en open source et `max_workers=N` en managé multi-tenant sur 1 service Railway) — et 100 % du vrai `git` côté employés et agents IA.**

---

## Le problème

Les agents IA (Claude Code, Codex, sandboxes éphémères) et les équipes travaillent naturellement sur **Git** : atomicité, historique complet, diffs, réversibilité (`revert`), gestion des conflits (`merge`/`rebase`), `stash`, `worktree`, commits partiels (`add -p`).

Mais Git natif **couple l'identité cryptographique de chaque commit au hash de l'arbre complet depuis `/`** :
- `sparse-checkout` / `--filter=blob:none` cachent des fichiers en local mais exposent tout l'historique et tous les messages de commit.
- `git filter-repo` / `git subtree` sont à sens unique et trop lents pour un usage quotidien.
- Multiplier des dizaines de dépôts Git casse l'arborescence unique et ne gère pas les sous-dossiers restreints (`hr/private/` dans `hr/`) ni les 200 espaces personnels.

À l'inverse, **Notion** et **Google Drive** offrent une arborescence unique avec partage granulaire par dossier, mais sans commits atomiques multi-fichiers, sans vrai diff/merge 3-voies, sans `worktree`/`stash` pour les agents, et avec une dérive fréquente des droits (« personne ne sait plus pourquoi X voit ce dossier »).

---

## La solution en un schéma (`server` modulaire)

```mermaid
flowchart TB
  subgraph Clients["Clients & Agents — 100 % vrai git + CLI optionnelle"]
    A["Alice (Mac / Claude Code)<br/>git + CLI gitfacet (RFC 9728)"]
    B["Bob (Sandbox éphémère)<br/>git clone --depth=1 · Device Flow"]
  end

  subgraph Server["1 binaire Rust server · N=1 (Open Source, 0 DB) ou N=multi (Railway + Postgres)"]
    GW["gateway (HTTP Smart Git)<br/>no-store · Vary: Authorization · /.well-known/oauth-protected-resource"]
    AUTH["1. auth (OidcAuthenticator)<br/>JWT + JWKS → Identity + claims (Clerk / Google / OIDC générique)<br/>401 refus · 503 IdP HS · 0 DB"]
    UP["2. upstream (WorkspaceResolver)<br/>Open source: StaticWorkspaceResolver (env vars, 0 DB)<br/>Managé Railway: ClerkDbWorkspaceResolver (org_id + Postgres + GitHub App)"]
    CORE["3. core (ACL + Push)<br/>2 passes sur même HEAD H · .org/ + .permissions<br/>:rev() + no-splice · pre-receive · cache LRU (ws_id, H)"]
    POOL["4. JoshPool (127.0.0.1)<br/>1 josh-proxy durci / workspace_id (allow*SHA1InWant=false)<br/>idle kill (0 Mo RAM) · disque gardé chaud · repack --cruft isolé"]
    GW --> AUTH --> UP --> CORE --> POOL
  end

  subgraph Truth["Unique source de vérité par workspace — Zéro lock-in"]
    GH[("Dépôt GitHub privé<br/>Code · Skills · Docs · .org/ · .permissions<br/>Écriture sur main : passerelle seule (ruleset D30)")]
  end

  A -->|"HTTPS Smart Git (Basic pass = JWT OIDC)"| GW
  B -->|"HTTPS Smart Git"| GW
  POOL <-->|"Git Smart HTTP (token upstream)"| GH
```

### Deux modes de déploiement, une seule image générique

- **Image générique open source ([`#12`](https://github.com/eltonio450/git-acl/issues/12), zéro DB) :** exécute `OidcAuthenticator` (Google Workspace, Okta, Entra, Keycloak ou IdP générique) + `StaticWorkspaceResolver` + `JoshPool` avec **`JOSH_POOL_MAX_WORKERS=1`** sur `/tmp/josh/default`. Variables d'env principales : `UPSTREAM_REPO_URL`, `UPSTREAM_TOKEN`, `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `PUBLIC_URL`, `ORG_DOMAIN` (détail MVP : [`design.md`](openspec/changes/mvp-phase-1/design.md)).
- **Déploiement propriétaire managé sur Railway ([`#13`](https://github.com/eltonio450/git-acl/issues/13)) :** consomme exactement la même image générique par digest sur **1 seul service Railway** + Postgres + volume `/cache/josh`, avec `ClerkDbWorkspaceResolver` (Clerk `org_id` + GitHub App) et `JoshPool` (`JOSH_POOL_MAX_WORKERS=N`, éviction LRU disque > 80 %). Même patron réutilisé pour la pipeline Google Workspace OIDC ([`#14`](https://github.com/eltonio450/git-acl/issues/14)).
- **Authentification OIDC seulement (aucun mode `dev` sans vérification dans le binaire) :** en développement local et en E2E, utiliser un faux fournisseur OIDC local ([`tests/idp/`](tests/idp/README.md)) avec le même code de vérification JWT/JWKS qu'en production.
- **Upgrades 0 coupure natifs :** la nouvelle révision répond `200 OK` sur `GET /ready` avant bascule du trafic et drainage des requêtes Git en cours.
- **Borne honnête du mode éphémère sans volume :** idéal pour le MVP **`skills`** (dépôt visé < 200 Mo, démarrage à froid visé < 5 s, réponse à chaud visée < 500 ms : hypothèses à mesurer, voir [`docs/roadmap.md`](docs/roadmap.md)). Au-delà d'environ 1 Go ou 20 000 commits, un volume persistant (comme sur Railway) ou un snapshot GCS/S3 de `/tmp` évite de re-cloner. Limites utilisateurs calquées sur GitHub : fichier ≤ 100 Mio et push ≤ 2 Gio (décision D26 de [`design.md`](openspec/changes/mvp-phase-1/design.md)).

---

### Les 4 piliers du design

1. **Company-as-Code dans un dépôt GitHub par workspace :** fichiers, `skills`, users, groupes (`.org/groups/*.yaml`), agents (`.org/agents.yaml`) et droits (`**/.permissions`) vivent dans le dépôt Git privé (jamais dupliqués en base de données ; en multi-tenant managé, la DB ne porte que le routage `workspace → repo`).
2. **Moteur de vues réversibles (`josh-proxy` durci via `JoshPool`, projet [`josh-project/josh`](https://github.com/josh-project/josh)) :** chaque utilisateur reçoit une chaîne de SHAs de commits Git **100 % valides**, projetée à la volée en deux passes sur la même tête épinglée `@<H>`. Au `git push`, `core` contrôle tout avant écriture puis `josh-proxy` inverse le filtre (`unapply`). Chaque workspace dispose de son propre processus `josh-proxy` durci (`allow*SHA1InWant=false`) et de son propre dossier cache.
3. **Sémantique d'historique stricte (`birth_commit`) :**
   - **Partage à `T10` :** le dossier apparaît à `T10` **sans exposer les brouillons `< T10`** (grâce à `no-splice` + `:rev` ; sans `no-splice`, josh greffe l'historique antérieur et le fait fuir). **Fast-forward pur, zéro réécriture.**
   - **Révocation à `T15` :** le dossier disparaît du présent **et** de l'historique local (`T10..T15`), ainsi que les anciennes versions d'un fichier déplacé vers un dossier fermé (D28).
   - **Ré-accès à `T20` :** réapparaît à `T20` en **fast-forward pur**, sans voir `T15..T19`.
4. **MVP focalisé & site séparé :** écriture directe sur `main` en Phase 1 ; Change Requests / PRs et site web produit **GitFacet** dans un front séparé ([`#11`](https://github.com/eltonio450/git-acl/issues/11)) en Phase 2 ; gros fichiers (LFS / S3 / Drive sous ACL) en Phase 3.

---

## Streams d'exécution ([Issues GitHub](https://github.com/eltonio450/git-acl/issues))

| Stream | Issues | Portée |
|---|---|---|
| `stream:auth` | [`#3`](https://github.com/eltonio450/git-acl/issues/3) · [`#4`](https://github.com/eltonio450/git-acl/issues/4) · [`#5`](https://github.com/eltonio450/git-acl/issues/5) | Protocole OIDC & RFC 9728, `OidcAuthenticator` + `tests/idp`, profils Clerk & Google |
| `stream:cli` | [`#6`](https://github.com/eltonio450/git-acl/issues/6) · [`#7`](https://github.com/eltonio450/git-acl/issues/7) | Socle CLI multi-serveurs + git credential helper, flux OIDC PKCE & Device Flow |
| `stream:e2e-core` | [`#8`](https://github.com/eltonio450/git-acl/issues/8) · [`#9`](https://github.com/eltonio450/git-acl/issues/9) · [`#10`](https://github.com/eltonio450/git-acl/issues/10) · [`#15`](https://github.com/eltonio450/git-acl/issues/15) | Lecture durcie 2 passes, push épinglé, `:rev`/`no-splice`, `WorkspaceResolver` & `JoshPool` |
| `stream:web` | [`#11`](https://github.com/eltonio450/git-acl/issues/11) | Site web produit GitFacet (landing, doc CLI/self-hosting, portail managé) |
| `stream:deploy` | [`#12`](https://github.com/eltonio450/git-acl/issues/12) · [`#13`](https://github.com/eltonio450/git-acl/issues/13) · [`#14`](https://github.com/eltonio450/git-acl/issues/14) | Image Docker générique GHCR (`N=1`), pipeline Clerk → Railway (`N=multi`), pipeline Google OIDC (`N=1`) |

---

## Documentation & schémas

| Ressource | Contenu |
|---|---|
| **[`docs/architecture-serveur.html`](docs/architecture-serveur.html)** | **4 schémas SVG autonomes** : serveur à 4 modules, Open Source (`N=1`) vs Managé Railway (`N=multi`), cycle de vie `JoshPool` + isolation des 4 caches, pipelines de livraison et décisions actées. |
| **[`docs/architecture.md`](docs/architecture.md)** | Architecture modulaire (`server`, `auth`, `WorkspaceResolver`, `core`, `JoshPool`), caching, modèle mathématique $\text{Visible}(C, u, \text{HEAD})$, optimisation `birth_commit`, trace `M1..M5`. |
| **[`docs/josh-filtres.html`](docs/josh-filtres.html)** | Fonctionnement réel des filtres josh en 5 schémas et lecture en deux passes. |
| **[`docs/naming.md`](docs/naming.md)** | Positionnement produit **GitFacet** (`gitfacet.com`) et veille concurrentielle. |
| **[`docs/permissions-spec.md`](docs/permissions-spec.md)** | Spécification complète de `.org/admins.yaml`, `.org/groups/*.yaml` et `**/.permissions`, rôles `read`/`write`/`admin`, algorithme de résolution et garde-fous du push. Schéma : [`docs/permissions.schema.json`](docs/permissions.schema.json). |
| **[`docs/protocol.md`](docs/protocol.md)** | Spécification protocole commande par commande : `clone`, `add`, `commit`, `worktree`, `pull` (normal / partage / révocation), `push`, `merge`, `rebase`, `cherry-pick`. |
| **[`docs/roadmap.md`](docs/roadmap.md)** | Feuille de route MVP serverless, résultats Phase 0, choix d'architecture du 9/12/2026 et lien vers les 5 streams GitHub. |
| **[`docs/decisions-a-trancher.md`](docs/decisions-a-trancher.md)** | Revue sécurité/architecture suite à la PR #1. |
| **[`tests/`](tests/)** | Bancs de test : hypothèses josh (`tests/phase0/`), vérification OIDC (`tests/idp/`), E2E serveur (`tests/e2e/`). Commande unique : `tests/run.sh`. |
| **[`openspec/`](openspec/)** | La proposition `openspec/changes/mvp-phase-1/` définit le périmètre détaillé du MVP ; les décisions ultérieures du 9/12/2026 (OIDC-only, `WorkspaceResolver`, `JoshPool`) sont suivies dans les issues `#3`–`#15` et `docs/architecture*.md`. |
| **[`site/index.html`](site/index.html)** | Simulateur interactif historique `M1..M7` (illustratif, resté au format v1). |
| **[`etdej/git-acl-demo`](https://github.com/etdej/git-acl-demo)** | Dépôt public de test « Company Brain » (entreprise fictive Acme). |
| **[`web/`](web/)** | Explorateur Next.js de `etdej/git-acl-demo` (à consolider avec `site/` dans [`#11`](https://github.com/eltonio450/git-acl/issues/11)). |
| **[`examples/company-repo/`](examples/company-repo/)** | Arborescence exemple historique d'un dépôt Company-as-Code. |

---

## Ouvrir le site d'architecture en local

```bash
open site/index.html
# ou sous Linux :
xdg-open site/index.html
```
