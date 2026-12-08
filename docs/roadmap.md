# Feuille de route — MVP `skills` → Produit complet

## Périmètre initial recommandé : **`skills`**

Démarrer par les **skills d'agents** (fichiers Markdown, YAML, petits scripts) permet de livrer rapidement un produit utilisable au quotidien sans bloquer sur les gros fichiers binaires dès le jour 1, tout en validant **100 % du cœur technique** (`josh-core`, `.permissions`, `birth_commit`, `pre-receive`, sandboxes).

---

## Phase 0 — PoC technique de validation (3 à 5 jours)

**Objectif :** lever les 3 risques techniques réels sur un dépôt de test avant d'écrire la couche produit.

- [ ] **Test 1 — Roundtrip `josh-core` sur `:rev(<=M2:empty)` + `no-splice` :**
  - Vérifier sur un vrai repo `M1..M6` (Alice, Bob, Carole, commit mixte `M2`) que :
    1. Le partage à `M3` produit un **fast-forward pur** (`A1`/`A2` intacts) sans historique `< M3`.
    2. Le `git push` d'Alice après `M3` (à travers `:rev(<=M2:empty)` + `no-splice`) réussit en roundtrip SHA identique.
    3. La révocation à `M6` retire `bob.md` de `M3..M6` et que `git fetch` avec `have G5` ne transfère que les métadonnées (pas les blobs de `alice/`).
- [ ] **Test 2 — Charge & cache :** mesurer temps CPU, RAM et latence `pull`/`push` de `josh-core` sur un monorepo simulé (2 000 commits, 100 utilisateurs / 15 équipes, 500 Mo) avec cache compositionnel.
- [ ] **Test 3 — Concurrence `main` :** vérifier le retry automatique côté proxy quand 10 agents poussent simultanément sur des dossiers disjoints.

**Critère Go / No-Go :** tous les tests 1–3 verts avec latence `pull`/`push` < 500 ms sur cache chaud.

---

## Phase 1 — MVP `git-acl-proxy` pour `skills` (2 à 3 semaines)

- [ ] **Serveur proxy Rust embarquant `josh-core`** (déployé sur container/Fly/AWS devant le repo GitHub privé unique).
- [ ] **Auth SSO / OIDC** (token court pour `git` via credential helper ou PAT scindé par user ; aucun accès direct GitHub pour les non-admins).
- [ ] **Parseur & compilateur `.org/admins.yaml`, `.org/groups/*.yaml` et `**/.permissions`** :
  - Indexation incrémentale des commits d'epochs.
  - Calcul de `birth_commit(u, path)` + génération du filtre `josh-core`.
  - Endpoint `explain(user, path)`.
- [ ] **Moteur `pre-receive` :**
  - Contrôles `read` / `write` / `admin` + `owners` de groupes.
  - Protection des sous-dossiers cachés `inherit: false` (`403` sur suppression/renommage parent).
  - Politique `push_mode: direct | pr` + validation YAML + garde frontière ACL sur les commits mixtes.
  - File de sérialisation + retry court sur `main`.
- [ ] **Intégration clients :** doc + setup 1 ligne pour Mac (`--filter=blob:none`, `pull.rebase true`, hook GC post-révocation) et sandboxes éphémères (`--depth=1 --filter=blob:none`).

---

## Phase 2 — Interface Web « façon Notion » & Gouvernance (3 à 4 semaines)

- [ ] **Explorateur d'arborescence web** filtré par `Perm(HEAD, user)` (rendu Markdown, historique par fichier/dossier, diffs, revert 1 clic).
- [ ] **Gestion des permissions en 1 clic :** panneau « Partager » façon Notion/Drive qui édite proprement `.permissions` ou `.org/groups/<team>.yaml` via commit ou PR GitHub.
- [ ] **Vue audit `explain` :** voir en 1 clic qui a accès à un dossier, via quel groupe et quel commit l'a accordé.
- [ ] **File de revue / PR légères :** approuver/commenter les modifications sur les dossiers en `push_mode: pr` sans jamais exposer l'UI GitHub brute aux non-devs.

---

## Phase 3 — Extension « Company Brain » complet (code, apps internes, gros fichiers)

- [ ] **Proxy gros fichiers couplé aux ACLs :** interception `/info/lfs/objects/batch` + pointeurs S3 / Google Drive contrôlés par la même fonction `Perm(HEAD, user)` (URLs pré-signées 60 s).
- [ ] **Support `history_on_grant: full`** pour les dossiers de code source / apps internes où les nouveaux arrivants ont besoin du `git blame` complet.
- [ ] **Intégration CI/CD** (GitHub Actions / déploiement d'apps internes directement depuis le monorepo maître).
