# Vague 2 : trois lots de travail disjoints

**Statut :** prêt à distribuer, 9 décembre 2026. Référence technique : [`saas-multitenant-blueprint.md`](saas-multitenant-blueprint.md), noté « le plan » ci-dessous. Chaque lot est confié à un ouvrier `Opus 5.5 Medium`.

| Lot | Nom | Objet | Issues |
|---|---|---|---|
| A | `Opus-Core` | Cœur modulaire de l'image mono-locataire, entretien des paquets, refus de l'amont, catalogue de scénarios | #22, #16, #23, #17 |
| B | `Opus-Pool` | Pool de josh, résolution du locataire SaaS, binaire et image SaaS, banc multi-locataire | #15 |
| C | `Opus-Web` | Application `web/` : Postgres, GitHub App, jetons, interface, image de production | — |

## 1. Règles communes

1. **Un fichier n'a qu'un propriétaire.** Chaque lot ne crée, ne modifie et ne supprime que les fichiers de sa liste (§3, §4, §5). La liste se lit par chemins : tout fichier sous un dossier listé appartient au lot.
2. **Besoin d'un fichier d'un autre lot :** l'ouvrier s'arrête sur ce point, le décrit dans son rapport (fichier, changement voulu, raison) et continue le reste. Il ne le modifie pas.
3. **Fichiers gelés pour tous :** `docs/design/**`, `cli/**`, `site/**`, `dist/release/**` (produit par la chaîne de publication), `openspec/specs/**` (mis à jour à l'archivage, voir le §5 du plan).
4. **Le plan fait foi.** Noms de paquets, signatures, variables d'environnement, format JSON et messages cités dans le plan sont repris tels quels. Un écart jugé nécessaire est signalé dans le rapport avec sa raison, pas décidé en silence.
5. **Aucun secret** dans le code, les tests, les journaux ni les messages de commit.
6. **Rapport de fin de lot :** la sortie des commandes d'acceptation, la liste des fichiers modifiés (`git diff --name-only`), les écarts au plan, les points à vérifier du §6 du plan qui concernent le lot.

## 2. Ordre, branches et interfaces

### 2.1 Ordre de travail

```text
A1 ──▶ A2 ──▶ A3 ──▶ A4 ──▶ A5          lot A (jalons du §2.10 du plan)
 │      │
 │      └──▶ B2 (binaire, image, banc)   lot B
 └──▶ B1 (les deux modules)

C : indépendant de A et de B, démarre tout de suite
```

| Lot | Branche de départ | Fusion |
|---|---|---|
| A | `main` | en premier |
| B | le commit A1 du lot A ; rebasé sur A2, puis sur la fin de A | après A |
| C | `main` | à tout moment |

Les lots A et B ne touchent aucun fichier commun : les rebasages de B sont sans conflit.

### 2.2 Passage de témoin A → B au jalon A1

Seule exception datée à la règle de propriété. Dans le commit A1, le lot A crée trois squelettes, puis n'y touche plus jamais :

| Squelette | Contenu créé par A |
|---|---|
| `server/modules/josh-pool/` | `Cargo.toml` (paquet `gitacl-josh-pool`) et `src/lib.rs` vide |
| `server/modules/tenant-saas/` | `Cargo.toml` (paquet `gitacl-tenant-saas`) et `src/lib.rs` vide |
| `server/crates/saas/` | `Cargo.toml` (paquet `gitfacet-saas`, §2.1 du plan) et `src/main.rs` réduit à `fn main() {}` |

Dépendances externes que A inscrit dans ces trois `Cargo.toml`, pour que `server/Cargo.lock` soit complet dès A1 :

| Paquet | Dépendances | Dépendances de test |
|---|---|---|
| `gitacl-josh-pool` | `gitacl-core`, `anyhow`, `tokio` (macros, rt-multi-thread, process, sync, time, fs, net, signal), `tracing`, `libc` | `tokio` |
| `gitacl-tenant-saas` | `gitacl-core`, `anyhow`, `reqwest` (mêmes options que `git-acl-gateway`), `serde`, `serde_json`, `base64`, `tokio` (macros, rt, sync, time), `tracing` | `axum`, `tokio` |
| `gitfacet-saas` | liste du §2.1 du plan, plus `anyhow`, `reqwest`, `tokio`, `tracing`, `tracing-subscriber` | — |

Après A1, ces trois dossiers appartiennent au lot B, `Cargo.toml` compris. **`server/Cargo.lock` reste au lot A** : le lot B n'ajoute aucune dépendance externe absente de ce fichier. S'il lui en faut une, il la demande (règle 2 du §1).

### 2.3 Interfaces entre lots

| N° | Interface | Fournie par | Utilisée par | Définition |
|---|---|---|---|---|
| I1 | Types et interfaces Rust de `gitacl-core`, dont `PackMaintenance` | A (jalon A1) | B | plan §2.2 et §2.7 |
| I2 | Bibliothèque `gitacl_gateway` : `Gateway`, `GatewayConfig`, `serve` | A (jalon A2) | B | plan §2.2 |
| I3 | Constructeurs `Oidc::from_env`, `Dev::new`, `JoshPolicy::new` | A (jalon A3) | B | plan §2.2 |
| I4 | `POST /api/internal/repo-token` et `GET /api/health` | C | B | plan §4.5 et ci-dessous |
| I5 | Contenu du jeton d'identité Clerk | réglage Clerk existant | A (`identity-oidc`), C (identifiant `user_…`) | plan §2.5 |
| I6 | Points d'entrée appelés par l'intégration continue | B et C | A (`ci.yml`) | §2.4 |
| I7 | Variables d'environnement | chaque lot pour les siennes | tous | §2.5 |

**I4, rappel du format exact.** Demande :

```json
{"user_id": "user_2abcDEF", "repo": "acme/company-brain", "refresh": false}
```

avec les en-têtes `Authorization: Bearer <INTERNAL_API_SECRET>` et `Content-Type: application/json`.

Réponses :

| Code | Corps |
|---|---|
| 200 | `{"workspace_id":"<uuid>","workspace_slug":"acme","repo":"acme/company-brain","branch":"main","token":"ghs_…","expires_at":"2026-12-09T15:04:05Z"}` |
| 400 | `{"error":"invalid_request","detail":"…"}` |
| 401 | `{"error":"unauthorized"}` |
| 403 | `{"error":"forbidden"}` |
| 503 | `{"error":"unavailable"}` |

`GET /api/health` : 200 `{"ok":true}` ou 503. Le lot B teste contre un faux plan de contrôle qui respecte ce format ; le lot C teste que ses réponses ont exactement ces champs.

**I5, contenu attendu du jeton d'identité :** `iss` = `OIDC_ISSUER`, `aud` = identifiant client de `gfct`, `sub` = `user_…`, `email`, `email_verified`, `exp`, `iat`. Signature RS256.

### 2.4 Points d'entrée pour l'intégration continue (I6)

Le lot A ajoute à `.github/workflows/ci.yml` trois tâches. Les deux dernières sont sautées tant que le script n'existe pas (condition d'étape `hashFiles(...) != ''`).

| Tâche | Commande | Script fourni par |
|---|---|---|
| `e2e-endurance` | `bash tests/e2e/run-endurance.sh` | A |
| `e2e-multitenant` | `bash tests/e2e/run-multitenant-e2e.sh` | B |
| `web` | `bash web/scripts/ci.sh` | C |

### 2.5 Variables d'environnement (I7)

| Variable | Lue par | Lot | Référence |
|---|---|---|---|
| `GITACL_LISTEN`, `PORT`, `GITACL_STATE_DIR`, `PUBLIC_URL`, `GITACL_MAX_FILE_BYTES`, `GITACL_MAX_PUSH_BYTES` | bibliothèque `gitacl_gateway` | A | plan §2.2 |
| `GITACL_REPO`, `GITHUB_REPO`, `GITACL_BRANCH` | `tenant-single` | A | plan §2.6 |
| `UPSTREAM_BACKEND`, `GITACL_UPSTREAM_TOKEN`, `GITHUB_TOKEN`, `GITACL_UPSTREAM_USER` | `upstream-*` | A | plan §2.6 |
| `IDENTITY_PROVIDER`, `OIDC_ISSUER`, `OIDC_AUDIENCES`, `OIDC_ORG_ID`, `OIDC_CLI_CLIENT_ID`, `OIDC_CLI_CLIENT_SECRET`, `OIDC_MAX_LIFETIME_SECS`, `ORG_DOMAIN`, `OIDC_USER_CLAIM` | `identity-*` | A | plan §2.5 |
| `GITACL_JOSH_URL`, `GITACL_JOSH_DIR` | `StaticJosh` | A | plan §2.6 |
| `GITACL_REPACK_SOFT_PACKS`, `GITACL_REPACK_HARD_PACKS`, `GITACL_REPACK_TIMEOUT_SECS`, `GITACL_GIT_BIN` | `PackMaintenance` | A | plan §2.7 |
| `JOSH_POOL_*`, `JOSH_PROXY_BIN`, `JOSH_REMOTE` | `JoshPool` | B | plan §3.2 |
| `GITFACET_CONTROL_URL`, `GITFACET_CONTROL_ALLOW_HTTP`, `GITFACET_CONTROL_TIMEOUT_MS`, `GITFACET_MEMBERSHIP_TTL_SECS`, `GITFACET_TOKEN_TTL_SECS` | `tenant-saas` | B | plan §3.1 |
| `INTERNAL_API_SECRET` | `tenant-saas` et `web` | B et C | plan §3.1, §4.5 |
| toutes les variables du §4.8 du plan | `web` | C | plan §4.8 |

---

## 3. Lot A — `Opus-Core`

### 3.1 Objectif

Découper la passerelle mono-locataire en cœur et modules (#22) sans changer son comportement, sauf trois changements voulus : nouvel ordre de la chaîne HTTP (plan §2.4), entretien automatique des paquets (#16), messages de refus de l'amont (#23). Corriger le catalogue de scénarios (#17).

### 3.2 Fichiers possédés

| Chemin | Remarque |
|---|---|
| `server/Cargo.toml`, `server/Cargo.lock`, `server/README.md` | |
| `server/crates/acl/**` | dont la nouvelle fixture `tests/fixtures/company-repo/` |
| `server/crates/core/**` | nouveau |
| `server/crates/gateway/**` | |
| `server/modules/identity-dev/**`, `identity-oidc/**`, `tenant-single/**`, `upstream-github/**`, `upstream-local-git/**`, `policy-josh/**` | nouveaux |
| `dist/Dockerfile`, `dist/entrypoint.sh`, `dist/assemble.sh`, `dist/docker-compose.yml`, `dist/railway/**`, et tout autre fichier existant directement sous `dist/` | sauf `dist/Dockerfile.saas`, `dist/saas/**` (lot B) et `dist/release/**` (gelé) |
| `tests/**` | sauf `tests/e2e/run-multitenant-e2e.sh`, `tests/e2e/run-saas-live-smoke.sh`, `tests/e2e/multitenant/**` (lot B) |
| `.github/workflows/**`, `.dockerignore` | |
| `examples/**`, `README.md` (racine) | `examples/company-repo/` est déplacé |
| `docs/**` | sauf `docs/design/**` (gelé) |
| `openspec/changes/passe2-coeur-modulaire/**` | nouveau |

Exception datée : les trois squelettes du §2.2, créés dans le commit A1 puis cédés au lot B.

### 3.3 Travail

Suivre les jalons A1 à A5 du §2.10 du plan. Détail par issue :

**#22 — découpage**

1. Créer `gitacl-core` : types, interfaces, `AclStore`, `Bounded`, `RepoPath`, `PackMaintenance` (plan §2.2, §2.3, §2.7).
2. Transformer `gateway` en bibliothèque générique plus binaire d'assemblage ; appliquer l'ordre chemin → identité → locataire → josh → droits et la table des réponses (plan §2.4).
3. Créer les six modules et leurs constructeurs (plan §2.2, §2.6). Ajouter `sub` et `OIDC_USER_CLAIM` (plan §2.5).
4. Déclarer les fonctionnalités Cargo (plan §2.1).
5. Adapter `dist/Dockerfile`, `dist/assemble.sh` (copier aussi `server/modules`), `tests/e2e/passerelle.Dockerfile`, les bancs (`UPSTREAM_BACKEND=local-git`).
6. Déplacer `examples/company-repo/` vers `server/crates/acl/tests/fixtures/company-repo/` et mettre à jour `server/crates/acl/tests/compile.rs`, `README.md` et les documents qui le citent, dans le même commit.
7. Mettre à jour `docs/architecture-modules.md`, écrire `docs/adr/ADR-007-pipeline-multi-locataire.md`, mettre à jour `server/README.md` (variables, entretien, messages).

**#16 — entretien des paquets** : plan §2.7. `StaticJosh` appelle `PackMaintenance` quand `GITACL_JOSH_DIR` est défini ; `dist/entrypoint.sh` l'exporte en mode tout-en-un ; écrire `tests/e2e/run-endurance.sh`.

**#23 — refus de l'amont** : plan §2.8. Classement dans `acl::push_policy`, branchement dans `push.rs`, journal par cause, ajout à R5 de l'absence de `pull --rebase`.

**#17 — catalogue** : plan §2.9.

**Écarts de spécification** : rédiger dans `openspec/changes/passe2-coeur-modulaire/` les trois écarts du lot A (plan §5).

### 3.4 Hors périmètre

- Aucun code dans `server/modules/josh-pool`, `server/modules/tenant-saas`, `server/crates/saas` au-delà des squelettes.
- Aucun changement dans `web/` ni `cli/`.
- L'image OSS garde son josh lancé par `entrypoint.sh` (décision D9 du plan).

### 3.5 Critères d'acceptation

Chaque ligne est une commande et son résultat attendu, lancée depuis la racine du dépôt.

| N° | Commande | Attendu |
|---|---|---|
| A-1 | `(cd server && cargo fmt --check)` | code 0 |
| A-2 | `(cd server && cargo clippy --all-targets --locked -- -D warnings)` | code 0 |
| A-3 | `(cd server && cargo test --locked)` | code 0, aucun test ignoré ajouté |
| A-4 | `(cd server && cargo build --locked -p git-acl-gateway --no-default-features --features tenant-single,policy-josh,identity-oidc,upstream-github)` | code 0 |
| A-5 | `(cd server && cargo tree --locked -p gitacl-core -e normal \| grep -cE 'gitacl-(identity\|tenant\|upstream\|policy\|josh)\|axum\|jsonwebtoken')` | `0` |
| A-6 | `(cd server && cargo tree --locked -p git-acl-gateway -e normal \| grep -cE 'gitacl-(tenant-saas\|josh-pool)')` | `0` |
| A-7 | `bash tests/e2e/run-core.sh` | code 0, tous les scénarios réussis, aucun retiré ni désactivé par rapport à `main` |
| A-8 | `bash tests/e2e/run-oidc-e2e.sh` | code 0, R1 à R5 réussis |
| A-9 | `bash tests/e2e/run-endurance.sh` | code 0 : 45 pushs et 45 clones réussis, jamais plus de 28 paquets, au moins une ligne de regroupement au journal, aucune occurrence de `slotmap` |
| A-10 | `./dist/assemble.sh /tmp/gitacl-dist && docker build -t git-acl-dist:ci /tmp/gitacl-dist && VERIFY_DOCKER_IMAGE=git-acl-dist:ci bash tests/ci/verify-dist-and-workflows.sh` | code 0 |
| A-11 | `grep -c 'à la racine\*\*' tests/e2e/SCENARIOS.md` puis `grep -c 'sans .@all. à la racine' tests/e2e/SCENARIOS.md tests/e2e/core/lib.sh` | `0` partout |
| A-12 | `test ! -e examples/company-repo && test -d server/crates/acl/tests/fixtures/company-repo` | code 0 |
| A-13 | `grep -rn 'réessayez après git pull --rebase' server tests` | aucune ligne |

**Tests unitaires exigés** (vérifiés par A-3) :

| Sujet | Cas |
|---|---|
| `RepoPath::parse` | chaque interdit du §2.3 du plan refusé (`@`, `:`, `~`, `%`, `..`, `//`, segment vide, segment finissant par `.git`, plus de 4 segments, plus de 255 octets) ; cas valides acceptés |
| Chaîne HTTP | sans identifiants sur un chemin bien formé : 401 quel que soit le dépôt ; avec identifiants sur un dépôt inconnu : 404 ; les deux 401 (sans jeton, jeton refusé) sont identiques ; `resolve` n'est jamais appelée avant une identité valide |
| `identity-oidc` | `external_subject` = `sub` ; `sub` vide refusé ; `OIDC_USER_CLAIM` absent, `email`, `preferred_username` ; valeur non conforme refusée |
| `AclStore` | deux locataires au même commit ont deux entrées de cache distinctes |
| `PackMaintenance` | commande construite contient `--cruft` et pas `-a` ; un push en cours retarde le regroupement ; un regroupement en cours retarde un push ; une lecture n'est pas retardée sous le seuil dur ; au seuil dur une lecture attend ; deux espaces de travail ne se bloquent pas ; échec de `git` → verrou rendu |
| `classify_upstream_failure` | une entrée au moins par ligne de la table du §2.8 du plan, dont la sortie du scénario R5 → `Denied` et `head_moved` prioritaire |
| Refus de l'amont | la ligne envoyée au client commence toujours par `git-acl: refusé : refs/heads/main : amont : ` ; aucune sortie de `git` n'y figure |

---

## 4. Lot B — `Opus-Pool`

### 4.1 Objectif

Livrer l'image SaaS multi-locataire : `ClerkSaasResolver`, `JoshPool`, le binaire `gitfacet-saas`, son image, et un banc hermétique qui prouve l'isolation entre deux organisations.

### 4.2 Fichiers possédés

| Chemin | Remarque |
|---|---|
| `server/modules/josh-pool/**` | à partir du squelette A1 |
| `server/modules/tenant-saas/**` | à partir du squelette A1 |
| `server/crates/saas/**` | à partir du squelette A1 |
| `dist/Dockerfile.saas` | nouveau |
| `dist/saas/**` | nouveau : `entrypoint.sh`, `railway.toml`, `README.md`, exemple de variables |
| `tests/e2e/run-multitenant-e2e.sh` | nouveau |
| `tests/e2e/run-saas-live-smoke.sh` | nouveau |
| `tests/e2e/multitenant/**` | nouveau : fichier Compose, amont à deux dépôts, faux plan de contrôle |
| `openspec/changes/saas-josh-pool/**` | nouveau |

Le lot B **lit** sans les modifier les fichiers du banc existant (`tests/e2e/versions.env`, `tests/e2e/oidc/mock-idp.py`, images de base de `dist/Dockerfile`).

### 4.3 Travail

| Jalon | Contenu | Dépend de |
|---|---|---|
| B1 | `gitacl-tenant-saas` (plan §3.1) et `gitacl-josh-pool` (plan §3.2), avec leurs tests unitaires. Le pool se teste avec un faux `josh-proxy` désigné par `JOSH_PROXY_BIN` et un faux disque | A1 |
| B2 | `server/crates/saas/src/main.rs` (plan §3.4), `dist/Dockerfile.saas`, `dist/saas/entrypoint.sh` | A2, A3 |
| B3 | Banc hermétique `tests/e2e/run-multitenant-e2e.sh` et script de contrôle en réel | B2 |
| B4 | Écarts de spécification du lot B (plan §5), `dist/saas/README.md` (variables, topologie Railway du §3.6 du plan) | B3 |

**Banc hermétique.** Tout tourne dans Docker, sans Internet :

- un amont local avec deux dépôts, `gitfacet/e2e-tenant-a` et `gitfacet/e2e-tenant-b`, chacun protégé par ses propres identifiants (le jeton de A ne lit pas B) ;
- un faux plan de contrôle qui respecte l'interface I4, dont l'état (membres, dépôts, jetons) se modifie pendant le test, et qui journalise chaque appel ;
- l'image SaaS construite avec `--build-arg CARGO_FEATURES=identity-dev`, `IDENTITY_PROVIDER=dev`, `JOSH_REMOTE` pointé sur l'amont local ;
- deux personnes : `alice` (organisation A) et `bob` (organisation B).

Scénarios obligatoires :

| N° | Scénario | Attendu |
|---|---|---|
| M01 | `alice` clone le dépôt A ; `bob` clone le dépôt B | deux succès, contenus corrects |
| M02 | `alice` demande le dépôt B, puis un dépôt qui n'existe pas | 404 dans les deux cas ; code, en-têtes et corps identiques |
| M03 | Sans identifiants : dépôt A, puis dépôt inexistant | 401 identiques ; aucun appel reçu par le plan de contrôle |
| M04 | Chemins piégés (`@`, `:`, `~`, `%2e%2e`, `..`, trois segments) avec les identifiants d'`alice` | 404 ; aucun appel au plan de contrôle ; aucun processus josh démarré |
| M05 | `bob` demande sur le dépôt B le commit de tête du dépôt A | refusé ; aucun objet de A n'est servi |
| M06 | Après M01 | le journal de l'amont montre que chaque dépôt n'a été lu qu'avec ses propres identifiants |
| M07 | `JOSH_POOL_IDLE_SECS=3` : attendre 6 s, puis re-cloner A | zéro processus `josh-proxy` après l'attente ; le dossier de A existe toujours ; le second clone réussit |
| M08 | `JOSH_POOL_MAX_WORKERS=1` : opérations A, B, A en séquence | trois succès ; jamais plus d'un processus `josh-proxy` |
| M09 | `JOSH_POOL_MAX_WORKERS=2`, `GITACL_REPACK_SOFT_PACKS=6` : remplir A jusqu'au seuil pendant que `bob` clone B en boucle | regroupement journalisé pour A seulement ; le nombre de paquets de A baisse ; aucune opération de B n'échoue ni n'attend ; les fichiers de paquet de B ne sont pas touchés |
| M10 | Retirer `alice` de l'organisation A dans le plan de contrôle (`GITFACET_MEMBERSHIP_TTL_SECS=2`) | 404 pour `alice` en 3 s au plus |
| M11 | Changer les identifiants amont du dépôt A, puis fournir les nouveaux au plan de contrôle | première opération : 502 ; le plan de contrôle reçoit ensuite une demande avec `"refresh": true` ; l'opération suivante réussit |
| M12 | Arrêter le plan de contrôle | `/ready` rend 503 ; une demande de dépôt non encore en cache rend 503, ni 401 ni 404 |

**Contrôle en réel** (`tests/e2e/run-saas-live-smoke.sh`), sur la préproduction et les dépôts privés `gitfacet/e2e-tenant-a` et `gitfacet/e2e-tenant-b` : reprend M01, M02, M03 avec de vrais jetons d'identité. Variables : `GITFACET_LIVE_URL`, `GITFACET_LIVE_TOKEN_A`, `GITFACET_LIVE_TOKEN_B`. Sans ces variables, le script affiche `SKIP` et sort en code 0.

### 4.4 Hors périmètre

- Aucun changement dans `gitacl-core`, `gateway`, les modules OSS, `server/Cargo.toml`, `server/Cargo.lock`.
- Aucun changement dans `web/`.
- Pas de fichiers de déploiement continu (issue #13).
- Pas de bascule de l'image OSS sur le pool (plan §3.7).

### 4.5 Critères d'acceptation

| N° | Commande | Attendu |
|---|---|---|
| B-1 | `(cd server && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings)` | code 0 |
| B-2 | `(cd server && cargo test --locked -p gitacl-josh-pool -p gitacl-tenant-saas -p gitfacet-saas)` | code 0 |
| B-3 | `git diff --exit-code <branche du lot A> -- server/Cargo.lock server/Cargo.toml` | code 0 (aucune différence) |
| B-4 | `(cd server && cargo tree --locked -p gitfacet-saas -e normal \| grep -cE 'gitacl-(identity-dev\|tenant-single\|upstream-)')` | `0` |
| B-5 | `docker build -f dist/Dockerfile.saas -t gitfacet-saas:test .` | code 0 |
| B-6 | `docker run --rm -e IDENTITY_PROVIDER=dev gitfacet-saas:test` | code non nul ; la sortie contient `module absent de cette image : identity-dev` |
| B-7 | `docker run --rm gitfacet-saas:test` (sans variables) | code non nul ; la sortie nomme la première variable obligatoire manquante ; aucun secret affiché |
| B-8 | `bash tests/e2e/run-multitenant-e2e.sh` | code 0 ; M01 à M12 réussis |
| B-9 | `bash tests/e2e/run-saas-live-smoke.sh` (sans variables) | code 0 ; la sortie contient `SKIP` |
| B-10 | `grep -rnE 'ghs_\|Bearer [A-Za-z0-9]' <journal de la passerelle produit par B-8>` | aucune ligne |

**Tests unitaires exigés** (vérifiés par B-2) :

| Sujet | Cas |
|---|---|
| `ClerkSaasResolver` | chaque ligne de la table « réponses de `web` » du §3.1 du plan ; dépôt ou sujet non conforme → `Unknown` sans appel réseau ; second appel dans la durée de vie → aucun appel réseau ; appartenance expirée → nouvel appel ; `upstream_denied` → l'appel suivant porte `"refresh": true` ; deux appels simultanés → un seul appel réseau ; jeton jamais plus de 45 min en cache ; la représentation de débogage ne contient pas le jeton ; adresse `http` refusée hors des cas permis |
| `JoshPool` | démarrage au premier bail seulement ; deux baux simultanés → un seul démarrage ; au-delà de `JOSH_POOL_MAX_WORKERS`, le plus ancien inactif est arrêté ; tous occupés → `Busy` après le délai ; arrêt sur inactivité ; pas d'arrêt d'un processus qui a un bail ; dossier conservé après arrêt ; nettoyage du disque du plus ancien au plus récent jusqu'au seuil bas, avec un faux disque ; un dossier en cours d'utilisation n'est jamais supprimé ; seuil critique → refus d'un nouvel espace de travail ; identifiant d'espace de travail non conforme refusé ; environnement du processus lancé : trois réglages de durcissement présents, aucune variable secrète |

---

## 5. Lot C — `Opus-Web`

### 5.1 Objectif

Faire de `web/` le plan de contrôle du SaaS : base Postgres Railway, installation de la GitHub App `GitFacet`, jetons d'installation limités à un dépôt, interface de gestion des dépôts par organisation Clerk, image de production.

### 5.2 Fichiers possédés

| Chemin | Remarque |
|---|---|
| `web/**` | tout le dossier, dont `web/Dockerfile`, `web/.dockerignore`, `web/railway.toml`, `web/scripts/**`, `web/db/**` |
| `openspec/changes/saas-web-github-app/**` | nouveau |

À supprimer dans ce périmètre : `web/vercel.json`, `web/app/git-token/`, la dépendance `@neondatabase/serverless`.

### 5.3 Travail

| Jalon | Contenu | Plan |
|---|---|---|
| C1 | `pg`, `lib/server/db.ts`, `db/migrate.mjs`, `db/migrations/0002_github_installations.sql`, scripts `npm test` et `npm run migrate`, `web/scripts/ci.sh` | §4.1, §4.2, §4.9 |
| C2 | `lib/server/github-token.ts` réel (jeton d'application, jeton d'installation, cache) ; nouvelle version de `lib/repo-token.ts` et de la route interne ; `/api/health` | §4.4, §4.5 |
| C3 | Installation : `/api/github/install`, `/api/github/callback`, `/api/github/claim`, `syncInstallation`, `/api/github/webhook` ; exclusions de `proxy.ts` | §4.3 |
| C4 | Routes d'organisation et interface : tableau de bord, page de dépôt, `/connect/choose`, suppression de `/git-token`, explorateur des droits paramétré | §4.3.2, §4.6 |
| C5 | `web/Dockerfile`, `output: "standalone"`, `web/railway.toml`, `.env.example` à jour, `web/README.md` (réglages de la GitHub App et de Clerk), écarts de spécification | §4.7, §4.8, §5 |

Rappels :

- Lire `web/AGENTS.md` et la documentation embarquée de Next.js avant d'écrire.
- La logique va dans `web/lib/` en fonctions à dépendances injectées ; les routes ne font que brancher. C'est ce qui rend les tests possibles sans réseau.
- Mettre à jour les commentaires de `web/lib/acl.ts` qui citent d'anciens documents de `docs/`.

### 5.4 Hors périmètre

- Aucun changement dans `server/`, `dist/`, `tests/`, `cli/`, `.github/`.
- Pas de facturation, pas de gestion des membres (elle reste dans Clerk).
- Pas de création réelle de la GitHub App ni de réglage Clerk : le lot documente les réglages dans `web/README.md` et signale les points V1, V2, V3 du §6 du plan.

### 5.5 Critères d'acceptation

| N° | Commande | Attendu |
|---|---|---|
| C-1 | `(cd web && npm ci && npm test)` | code 0 |
| C-2 | `(cd web && npx tsc --noEmit)` | code 0 |
| C-3 | `bash web/scripts/ci.sh` | code 0 ; enchaîne installation, tests, vérification des types et `npm run build` avec des valeurs factices |
| C-4 | `bash web/scripts/test-migrations.sh` | code 0 : démarre un Postgres jetable dans Docker, lance `node db/migrate.mjs` deux fois (la seconde n'applique rien), vérifie la présence des tables `github_installations`, `github_webhook_deliveries` et des colonnes ajoutées, puis vérifie qu'un fichier de migration modifié après coup fait échouer le lanceur |
| C-5 | `docker build -t gitfacet-web:test web` | code 0 |
| C-6 | `docker run --rm --entrypoint id gitfacet-web:test -u` | une valeur différente de `0` |
| C-7 | `grep -rn '@neondatabase' web --include='*.ts' --include='*.tsx' --include='*.json' --include='*.mjs' --exclude-dir=node_modules` | aucune ligne |
| C-8 | `test ! -e web/vercel.json && test ! -d web/app/git-token` | code 0 |
| C-9 | `grep -rnE 'etdej/git-acl-demo\|CLERK_GIT_JWT_TEMPLATE' web --exclude-dir=node_modules --exclude-dir=.next` | aucune ligne |
| C-10 | `grep -c 'standalone' web/next.config.ts` | `1` ou plus |

**Tests exigés** (vérifiés par C-1), sans aucun appel réseau réel :

| Sujet | Cas |
|---|---|
| Route interne | champs exacts de la réponse 200 (`workspace_id`, `workspace_slug`, `repo`, `branch`, `token`, `expires_at`) ; 401 sans secret ou secret faux ; 400 sur `user_id` ou `repo` mal formés ; 403 identique pour dépôt inconnu, dépôt désactivé, installation suspendue, utilisateur non membre ; dans ces quatre cas, Clerk et Postgres sont appelés le même nombre de fois ; `refresh: true` contourne le cache ; 503 si une dépendance échoue |
| Jeton d'application | vérifiable avec la clé publique correspondante ; algorithme RS256 ; `iss` = `GITHUB_APP_ID` ; durée de 10 minutes au plus ; clé acceptée en PEM, en PEM à `\n` littéraux et en base64 |
| Jeton d'installation | corps de la demande exactement `{"repositories":["<repo_name>"],"permissions":{"contents":"write","metadata":"read"}}` ; deux demandes rapprochées → un seul appel ; deux demandes simultanées → un seul appel ; entrée ignorée à moins de 10 minutes de l'échéance ; table des erreurs du §4.4 du plan |
| `state` | signature fausse, échéance dépassée, utilisateur différent, cookie absent ou différent → refus |
| Retour d'installation | `installation_id` absent de la liste de l'utilisateur → refus et aucune écriture ; membre non administrateur de l'organisation GitHub → refus ; non administrateur de l'organisation Clerk → refus ; installation déjà rattachée à une autre organisation → refus ; `setup_action=request` → aucune écriture ; cas nominal → espace de travail, installation et dépôts écrits |
| Webhook | signature valide acceptée ; absente, mal formée, fausse, ou corps modifié d'un octet → 401 ; même livraison reçue deux fois → traitée une fois ; chaque ligne de la table du §4.3.7 du plan ; installation inconnue → 200 sans écriture |
| Synchronisation | ajout, retrait, renommage (reconnu par `github_repo_id`), installation disparue (404), plusieurs pages de résultats ; `enabled` selon `repository_selection` |
| Routes d'organisation | un membre lit mais ne modifie pas ; un administrateur d'une autre organisation ne voit ni ne modifie rien ; en-tête `Origin` étranger refusé |
| Migrations | fichiers appliqués dans l'ordre ; empreinte modifiée → échec |

**Contrôle visuel** (à joindre au rapport) : captures du tableau de bord vide, du tableau de bord avec une installation et deux dépôts, de la page d'un dépôt avec ses deux commandes, en largeur d'ordinateur et de téléphone.

---

## 6. Vérification de la disjonction

À lancer par l'orchestrateur sur chaque branche de lot, depuis la racine. Chaque commande ne doit rien afficher.

**Lot C :**

```bash
git diff --name-only main...<branche-C> | grep -vE '^(web/|openspec/changes/saas-web-github-app/)'
```

**Lot B** (comparé au commit A1 dont il part) :

```bash
git diff --name-only <commit-A1>...<branche-B> \
  | grep -vE '^(server/modules/(josh-pool|tenant-saas)/|server/crates/saas/|dist/Dockerfile\.saas$|dist/saas/|tests/e2e/(run-multitenant-e2e\.sh|run-saas-live-smoke\.sh)$|tests/e2e/multitenant/|openspec/changes/saas-josh-pool/)'
```

**Lot A**, en deux temps. Rien hors de son périmètre :

```bash
git diff --name-only main...<branche-A> \
  | grep -vE '^(server/|dist/|tests/|\.github/|\.dockerignore$|examples/|README\.md$|docs/|openspec/changes/passe2-coeur-modulaire/)'
```

Rien dans les zones réservées (les squelettes de A1 sont la seule sortie admise de la seconde commande, et seulement pour les fichiers `Cargo.toml`, `src/lib.rs`, `src/main.rs`) :

```bash
git diff --name-only main...<branche-A> \
  | grep -E '^(docs/design/|dist/release/|dist/Dockerfile\.saas$|dist/saas/|tests/e2e/(run-multitenant-e2e\.sh|run-saas-live-smoke\.sh)$|tests/e2e/multitenant/)'
git diff --name-only main...<branche-A> \
  | grep -E '^(server/modules/(josh-pool|tenant-saas)/|server/crates/saas/)'
```

**Fichiers gelés**, pour les trois branches :

```bash
git diff --name-only main...<branche> | grep -E '^(docs/design/|cli/|site/|dist/release/|openspec/specs/)'
```

## 7. Vérification finale après fusion des trois lots

| N° | Commande | Attendu |
|---|---|---|
| F-1 | `(cd server && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked)` | code 0 |
| F-2 | `bash tests/e2e/run-core.sh && bash tests/e2e/run-oidc-e2e.sh && bash tests/e2e/run-endurance.sh && bash tests/e2e/run-multitenant-e2e.sh` | code 0 |
| F-3 | `bash web/scripts/ci.sh` | code 0 |
| F-4 | Démarrer l'image `web` et l'image SaaS ensemble, la seconde pointée sur la première par `GITFACET_CONTROL_URL` ; appeler `/ready` sur la passerelle | 200 : la passerelle joint le vrai `/api/health` |
| F-5 | Même montage : une demande de dépôt inconnu avec une identité valide | 404, et `web` a reçu un `POST /api/internal/repo-token` au format I4 |

F-4 et F-5 sont le seul contrôle qui fait parler le vrai lot B au vrai lot C. Ils reviennent à l'orchestrateur, avant l'étape d'intégration du §3.7 du plan.
