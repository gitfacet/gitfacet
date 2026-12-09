# Plan de remédiation — cahier des charges de la Vague 2 (`Opus-Sec`)

État : 9 décembre 2026, base `e22268e`. Ce document dit **quoi modifier, où, et comment le prouver**. Les constats (`SEC-xx`) sont décrits dans [`audit-findings.md`](audit-findings.md), le contexte dans [`threat-model.md`](threat-model.md).

Trois livrables de code sont attendus :

1. les correctifs, par lots (§ 2 à § 6) ;
2. le banc `tests/e2e/run-security.sh` (§ 8) ;
3. les portes de sécurité dans `.github/workflows/ci.yml` (§ 9).

## 1. Règles de travail

1. **Tests d'abord.** Pour chaque constat marqué « rouge attendu » au § 8, écrire le test, le voir échouer sur `e22268e`, puis corriger. Un test « à confirmer » qui passe d'emblée au vert reste dans le banc comme garde-fou, et le constat est reclassé dans `audit-findings.md`.
2. **Un lot = une PR**, dans l'ordre du tableau. Le lot A ne touche aucun code Rust et part en premier.
3. **Ne pas casser l'existant.** `cargo test` (`server/`, `cli/`), `tests/run.sh`, `tests/e2e/run-core.sh`, `tests/e2e/run-oidc-e2e.sh` et `tests/ci/verify-dist-and-workflows.sh` restent verts. Les adaptations de tests exigées par un correctif sont listées avec lui.
4. **Conflits sur `server/crates/*`.** D'autres chantiers de la Vague 2 déplacent ce code (ADR-003). Règles :
   - tout code nouveau va dans un **fichier nouveau** (`server/crates/gateway/src/limits.rs`, `server/crates/gateway/src/gitcmd.rs`) ;
   - dans les fichiers existants, des modifications courtes et locales, une fonction à la fois ;
   - aucun renommage, aucun déplacement, aucune mise en forme de masse ;
   - annoncer au coordinateur les fonctions touchées (liste au § 11) avant de commencer.
5. **Échec fermé.** En cas de doute ou d'erreur, la passerelle refuse. Aucun repli silencieux.
6. **Aucun secret dans un message d'erreur, un journal ou un test.** Les valeurs de test sont des marqueurs reconnaissables (§ 8.2).
7. **Valeurs par défaut sûres, réglage explicite pour assouplir.** Toute nouvelle variable d'environnement est ajoutée à la table de `server/README.md`.

### Ordre des lots

| Lot | Contenu | Constats | Priorité |
|---|---|---|---|
| A | Workflows GitHub | SEC-01, 06, 23 | Bloquant, avant toute ouverture du dépôt |
| B1 | Identité | SEC-02, 08, 19, 22 | Bloquant |
| B2 | Push | SEC-03, 04, 14 | Bloquant |
| B3 | Disponibilité | SEC-05, 12, 15 | Haute |
| B4 | Réponses et journaux | SEC-11, 13, 25, 26 | Moyenne |
| B5 | `git` et dossier d'état | SEC-20, 21 | Moyenne |
| C | Image et conteneur | SEC-16, 17, 18, 28 | Haute |
| D | CLI `gfct` | SEC-27, 08 (partie CLI) | Moyenne |
| E | Web existant | SEC-07, 24 | Moyenne |
| F | Banc de sécurité et portes CI | tous | Écrit au fil des lots, finalisé en dernier |

Les constats SEC-09 et SEC-10 sont des exigences de conception (§ 7) : aucun code en Vague 2, mais rien de ce qui est écrit ne doit les contredire.

### Nouvelles variables d'environnement

| Variable | Défaut | Rôle |
|---|---|---|
| `GITACL_MAX_PUSH_BYTES` (existante) | 268 435 456 (256 Mio, au lieu de 2 Gio) | Taille maximale d'un push décompressé |
| `GITACL_MAX_CONCURRENT_PUSHES` | 2 | Pushs traités en même temps |
| `GITACL_MAX_CONNECTIONS` | 256 | Requêtes en cours en même temps |
| `GITACL_GIT_TIMEOUT_SECS` | 120 | Durée maximale d'une commande `git` |
| `GITACL_UPSTREAM_TIMEOUT_SECS` | 60 | Inactivité maximale sur un appel à josh |
| `GITACL_PUSHES_PER_MINUTE` | 6 | Pushs acceptés par identité et par minute |
| `GITACL_DEV_ALLOW_REMOTE` | absent | `1` : autorise le mode `dev` hors boucle locale (bancs seulement) |
| `OIDC_MAX_LIFETIME_SECS` (existante) | 3 600 (au lieu de 86 400) | Durée de vie maximale d'un jeton |
| `OIDC_ALLOW_ANY_VERIFIED_EMAIL` | absent | `1` : autorise le démarrage sans `ORG_DOMAIN` ni `OIDC_ORG_ID` (bancs seulement) |

---

## 2. Lot A — Workflows GitHub (SEC-01, SEC-06, SEC-23)

### A1. `.github/workflows/cd-dist.yml`

1. Permissions au niveau du workflow : `contents: read`.
2. Deux jobs au lieu d'un :
   - **`package`** (`contents: read`) : checkout, `assemble.sh`, construction Docker, contrôle rapide, calcul de `sha256sum` de l'arborescence assemblée dans `DIST_SHA256SUMS`, envoi de l'artéfact `dist-release`.
   - **`publish`** (`needs: package`, `permissions: contents: write`) : checkout de `main`, téléchargement de l'artéfact, commit, `git push`. **N'exécute aucun script du dépôt.**
3. Condition des deux jobs :

   ```yaml
   if: >-
     (github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main') ||
     (github.event.workflow_run.conclusion == 'success' &&
      github.event.workflow_run.event == 'push' &&
      github.event.workflow_run.head_branch == 'main' &&
      github.event.workflow_run.head_repository.full_name == github.repository)
   ```
4. `actions/checkout` : `persist-credentials: false` dans `package`. Dans `publish`, le jeton est nécessaire pour pousser : le garder, mais ce job ne lance aucun code du dépôt.
5. Ligne 40 : passer `head_sha` par `env:` (`SOURCE_COMMIT: ${{ … }}`) au lieu de l'interpoler dans le script.

### A2. `.github/workflows/cd-railway.yml`

1. Même condition que A1 (avec `workflows: [cd-dist]`).
2. `environment: production` sur le job `deploy`.
3. Vérifier `DIST_SHA256SUMS` après téléchargement de l'artéfact (`sha256sum -c`).
4. Ligne 78 : version exacte, par exemple `npm install --no-audit --no-fund --ignore-scripts -g @railway/cli@<version>` ; relever la version courante au moment du correctif et l'écrire en clair.
5. Déclenchement manuel : supprimer le ré-assemblage local (l.48-53) ; un déploiement manuel redéploie le `dist/release` déjà présent sur `main`.

### A3. Épinglage (les trois workflows)

1. Remplacer chaque `uses: propriétaire/action@étiquette` par `uses: propriétaire/action@<empreinte de 40 caractères> # vX.Y.Z`. Obtenir l'empreinte ainsi : `gh api repos/<propriétaire>/<action>/commits/<étiquette> --jq .sha`. **Ne pas recopier d'empreinte de mémoire.**
2. `dtolnay/rust-toolchain@master` → empreinte de commit ; la version de Rust reste fixée par `toolchain: ${{ env.RUST_TOOLCHAIN }}`.
3. Créer `.github/dependabot.yml` : écosystèmes `github-actions` (`/`), `cargo` (`/server`, `/cli`), `npm` (`/web`, `/tests/idp`), `docker` (`/dist`), fréquence hebdomadaire.
4. Créer `.github/CODEOWNERS` : `/.github/`, `/dist/`, `/server/crates/gateway/src/identity.rs`, `/docs/security/` → le propriétaire du dépôt.

### A4. Adapter `tests/ci/verify-dist-and-workflows.sh`

Le script vérifie aujourd'hui `permissions.contents == write` sur `cd-dist`. Le remplacer par : niveau workflow en lecture ; job `publish` en écriture ; présence des trois conditions de A1 dans `cd-dist` et `cd-railway` ; **aucun `uses:` sans empreinte de 40 caractères** dans `.github/workflows/*.yml` ; aucun `npm install -g` sans `@version`. Garder les invariants existants (`actions: read` avec `run-id`, `push: false`, `include-hidden-files: true`, `dtolnay/rust-toolchain` présent dans `e2e-core` et `e2e-oidc-cli`).

---

## 3. Lot B — Passerelle (`server/`)

### B1. Identité — `server/crates/gateway/src/identity.rs`

| # | Constat | Modification |
|---|---|---|
| B1.1 | SEC-02 | Dans `ProviderConfig::from_env` (l.134-145) : si `org_domain` **et** `org_id` sont absents → `bail!("configuration invalide : ORG_DOMAIN ou OIDC_ORG_ID est obligatoire")`, sauf `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1` (avertissement `warn` à chaque démarrage). |
| B1.2 | SEC-02 | Si `org_id` seul : `warn!` « deux emails de domaines différents avec la même partie locale sont la même personne ». |
| B1.3 | SEC-02 | `Claims` (l.171-183) : ajouter `sub: Option<String>`. Dans `proxy.rs:271-272`, après `Verdict::Person`, journaliser `info!(user, sub, email_domain)` (jamais le jeton). Demande un `Verdict::Person` enrichi ou une structure à part : choisir la solution la plus locale. |
| B1.4 | SEC-22 | `Claims` : ajouter `nbf: Option<i64>`. Dans `check_claims` : `nbf > now + CLOCK_SKEW` → refus « jeton pas encore valable ». |
| B1.5 | SEC-22 | `get_json` (l.418-427) : lire en flux et refuser au-delà de 1 Mio ; client construit avec `.redirect(reqwest::redirect::Policy::none())` (l.350-353). |
| B1.6 | SEC-22 | `refresh_keys` (l.374-416) : ne garder que les clés `kty == "RSA"`, `use` absent ou `"sig"`, `alg` absent ou `"RS256"`, module d'au moins 2 048 bits ; 16 clés au plus ; un JWKS sans aucune clé retenue = échec (les anciennes clés restent). |
| B1.7 | SEC-22 | `key_for` (l.429-453) : pendant le délai de 30 s, si le dernier chargement a **réussi**, un `kid` inconnu rend `Refused` (401), pas `Unavailable` (503). |
| B1.8 | SEC-08 | `DEFAULT_MAX_LIFETIME` (l.25-29) → 3 600. |
| B1.9 | SEC-26.5 | `check_claims` : `checked_add` / `checked_sub` sur `exp`, `iat` ; dépassement = refus. |
| B1.10 | SEC-19 | `main.rs:27-31` : en `dev`, si `cfg.listen.ip()` n'est pas une adresse de boucle locale et `GITACL_DEV_ALLOW_REMOTE != "1"` → erreur de démarrage. |

**Tests à adapter dans le même commit :**

- `tests/ci/verify-dist-and-workflows.sh` : `smoke-clerk` reçoit `-e OIDC_ORG_ID=org_test` ; `smoke-dev` reçoit `-e GITACL_DEV_ALLOW_REMOTE=1`.
- `tests/e2e/run-oidc-e2e.sh` : `start_gw` reçoit `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1` **ou** (mieux) `ORG_DOMAIN=<domaine des emails signés par le banc>` ; R2 (24 h acceptées) passe `OIDC_MAX_LIFETIME_SECS=86400` explicitement ; R4 reste tel quel.
- `tests/e2e/compose.yaml` : service `passerelle` en `dev` dans un conteneur → `GITACL_DEV_ALLOW_REMOTE: "1"`.
- `dist/railway/README.md`, `server/README.md` : `OIDC_ORG_ID` ou `ORG_DOMAIN` obligatoire ; durée par défaut 1 h.
- **Production actuelle** : vérifier avant déploiement que le service Railway a `OIDC_ORG_ID` ou `ORG_DOMAIN`, et `OIDC_MAX_LIFETIME_SECS=86400` si Clerk émet des jetons de 24 h. Sinon la passerelle ne démarre plus ou refuse tous les jetons (voir § 12).

Tests unitaires à ajouter (`identity.rs`, module `tests`) : démarrage refusé sans domaine ni organisation ; `nbf` futur refusé ; JWKS avec clé EC ou RSA 1 024 bits ignorée ; `exp = i64::MAX` refusé sans panique.

### B2. Push — `server/crates/gateway/src/push.rs`, `server/crates/acl/src/push_policy.rs`

| # | Constat | Modification |
|---|---|---|
| B2.1 | SEC-03 | `Work::index_pack` (l.688-692) : `["index-pack", "--stdin", "--fix-thin", "--strict", "--max-input-size=<max_push>"]`. Vérifier que `--strict` ne rejette pas les pushs légitimes des bancs (zéro-padding de modes, etc.) ; en cas de faux refus, utiliser `--strict=<liste>` limitée aux contrôles sûrs et le documenter. |
| B2.2 | SEC-03 | Nouvelle méthode `Work::assert_complete(new, base)` appelée dans `run_push` **juste après l'étape 6** (l.338-343), donc avant l'étape 9 : `git rev-list --objects --missing=print <new> [^<base>]`. Toute ligne commençant par `?` → `refuse(Code::Format)` avec le message fixe « paquet incomplet » (sans identifiant d'objet). Quand `base` est absente (premier push), pas d'exclusion. |
| B2.3 | SEC-03 | `Work::sizes` (l.792-815) : une ligne `<oid> missing` rend `Err`. `Work::entry` (l.774) : remplacer `unwrap_or(0)` par une erreur si l'identifiant n'est pas dans la table. |
| B2.4 | SEC-03 | Étape 9 (l.401-413) : la récupération non filtrée de H se fait dans un **second** `Work` (`Work::new` à nouveau). Les commits à rejouer y sont transférés par `git fetch <chemin du premier dépôt> <new>` **après** B2.2 : le premier dépôt est complet, donc ce transfert n'apporte que des objets que le client a réellement fournis ou voit déjà. Le rejeu et le `git push` partent du second dépôt. |
| B2.5 | SEC-03 | Après le rejeu, garde-fou : pour chaque changement rejoué, l'identifiant écrit doit appartenir à l'ensemble des objets listés par `rev-list --objects <new> ^<base>` dans le premier dépôt. Sinon erreur interne, rien n'est poussé. |
| B2.6 | SEC-04 | `receive` (l.130-236) : avant de lire le corps, (a) refuser si `Content-Length` > `max_push + COMMANDS_SLACK` ; (b) calculer les droits à H (déjà fait plus bas, l.273-301 : remonter ce calcul) et refuser `non-autorise` si l'identité n'a aucun droit d'écriture, sans lire le corps ; (c) prendre un permis du sémaphore `GITACL_MAX_CONCURRENT_PUSHES` par `try_acquire` ; à défaut 503 + `Retry-After: 5`. |
| B2.7 | SEC-04 | Lecture du corps en flux vers un fichier du dépôt temporaire (`<work>/incoming`, `0600`), plafonnée ; si `Content-Encoding: gzip`, décompression en flux vers `<work>/incoming.plain`, plafonnée. Les commandes sont lues en tête de fichier (elles tiennent dans `COMMANDS_SLACK`) ; le paquet est donné à `git index-pack` par `stdin` ouvert sur le fichier, à la bonne position. Supprimer les copies `to_vec()` (`pktline.rs:247`, `push.rs:589` pour ce chemin). Délai d'inactivité de 30 s entre deux blocs reçus. |
| B2.8 | SEC-04 | `config.rs:29-32` : défaut de `max_push_bytes` à 256 Mio. |
| B2.9 | SEC-14 | `push_policy.rs`, `check_push` : (a) tout `.permissions` créé ou modifié dont le dossier ne passe pas `acl::compile::check` → refus `format : nom de dossier non pris en charge` ; (b) tout fichier dont le chemin ne passe pas `check` et qui apparaît dans un dossier dont les lecteurs sont un sous-ensemble strict de ceux de son dossier d'origine (cas du déplacement vers un dossier fermé, `periods.rs:359-383`) → même refus. Exposer `check` en `pub` si nécessaire. |
| B2.10 | SEC-14 | Test de propriété dans `server/crates/acl/tests/` : pour tout push accepté par `check_push` sur le jeu d'essai, `compile` et `view` réussissent pour chaque identité. |
| B2.11 | SEC-15 | Limite par identité : `GITACL_PUSHES_PER_MINUTE` (fenêtre glissante en mémoire, table bornée à 4 096 identités). Dépassement → refus Git lisible « trop de pushs, réessayez dans une minute ». |

**Attention au banc existant** : `C12` (deux pushs simultanés) doit rester vert avec un sémaphore à 2 ; `X12` (fichier trop gros) utilise 2 Mio et reste sous les nouveaux plafonds.

### B3. Disponibilité — `main.rs`, `proxy.rs`, `acl_store.rs`, nouveau `limits.rs`

| # | Constat | Modification |
|---|---|---|
| B3.1 | SEC-05 | `main.rs:32` : `reqwest::Client::builder().connect_timeout(5 s).read_timeout(GITACL_UPSTREAM_TIMEOUT_SECS).redirect(Policy::none()).build()`. Pas de délai global (`timeout`) : un clone peut durer. |
| B3.2 | SEC-05 | Nouveau `gitcmd.rs` : un seul constructeur `git_command(dir, auth) -> Command` (voir B5.2) avec `kill_on_drop(true)`. Une seule fonction d'exécution qui entoure `wait_with_output` de `tokio::time::timeout(GITACL_GIT_TIMEOUT_SECS)`. `push.rs:543-605` et `acl_store.rs:702-719, 1028-1044` l'appellent. |
| B3.3 | SEC-05 | `main.rs:67-69` : ajouter `tower::limit::GlobalConcurrencyLimitLayer::new(GITACL_MAX_CONNECTIONS)` (dépendance `tower` avec la fonctionnalité `limit` ; `Cargo.lock` mis à jour). Les requêtes en trop attendent ; ajouter `tower::load_shed` + 503 si l'attente n'est pas souhaitée. `/healthz` reste hors limite (routes séparées). |
| B3.4 | SEC-05 | `proxy.rs:461` (`to_bytes` de `upload`) : entourer d'un délai de 30 s. |
| B3.5 | SEC-05 | `main.rs` après `Config::from_env` : supprimer tout le contenu de `<state_dir>/pushes/` (restes d'un arrêt brutal). |
| B3.6 | SEC-05, 26.7 | `main.rs:74-76` : arrêt propre sur `SIGTERM` **et** `SIGINT` (`tokio::signal::unix`). Vérifier que `entrypoint.sh:80-112` envoie bien un signal géré. |
| B3.7 | SEC-05 | `acl_store.rs:274-293` : le verrou `loading` n'est jamais tenu au-delà des délais B3.1/B3.2 ; ajouter un test avec une source lente qui prouve qu'une seconde requête finit en erreur 503 bornée, pas en attente infinie. |
| B3.8 | SEC-05 | Protection contre les en-têtes lents : remplacer `axum::serve` par une boucle `hyper-util` avec `header_read_timeout(10 s)`, **ou** documenter dans `server/README.md` que la passerelle doit être derrière un frontal qui impose ce délai (cas de Railway). Choix par défaut : documenter, et ouvrir un ticket. |
| B3.9 | SEC-12 | `proxy.rs:344-363` : mémoriser le résultat de `/ready` 5 s (`Mutex<(Instant, StatusCode)>`), une seule sonde à la fois. |
| B3.10 | SEC-15 | `/ready` : en mode tout-en-un, lire le nombre de fichiers `*.pack` de `<JOSH_LOCAL_DIR>/overlay/objects/pack` (variable transmise par l'entrypoint, facultative) ; 503 au-delà de 28. Le regroupement lui-même est fait par l'entrypoint (C2.7). |

### B4. Réponses et journaux — `proxy.rs`, `config.rs`, `acl_store.rs`

| # | Constat | Modification |
|---|---|---|
| B4.1 | SEC-11 | `proxy.rs:263-270` : si le chemin se termine par `/info/refs`, `/git-upload-pack` ou `/git-receive-pack`, authentifier **avant** de répondre 404. Anonyme → 401 partout ; authentifié + mauvais dépôt → 404. Les autres chemins gardent 404 direct. Adapter les tests unitaires de `proxy.rs` et les cas de `tests/e2e/proxy-cases` qui attendent 404 sans jeton sur ces formes. |
| B4.2 | SEC-13 | `proxy.rs:528-538` : si `resp.status() != 200`, journaliser (`error!`, corps tronqué à 300 caractères, en `{:?}`) et rendre `bad_gateway()`. |
| B4.3 | SEC-25 | `config.rs:9-27` : `upstream_auth: Option<Secret>` où `Secret(String)` implémente `Debug` et `Display` par `***` et expose `expose(&self) -> &str`. Mettre `Secret` dans `limits.rs` ou un petit `secret.rs`. |
| B4.4 | SEC-25 | `identity.rs:468` et `proxy.rs:274, 281` : tout texte venu du jeton ou de l'émetteur écrit avec `{:?}` et tronqué à 200 caractères. |
| B4.5 | SEC-25 | `proxy.rs:375, 510` : au niveau `info`, remplacer `%filter` par `filter_len` et les 12 premiers caractères du SHA-256 du filtre ; le texte complet seulement en `debug`. |
| B4.6 | SEC-25 | `acl_store.rs:862-866` : corps de josh tronqué à 300 caractères, en `{:?}`. |
| B4.7 | SEC-26.1 | `proxy.rs:309-321` : en `oidc`, `PUBLIC_URL` obligatoire au démarrage (lue une fois dans `Config`) ; supprimer le repli sur `Host`. `smoke-clerk` et `start_gw` la fournissent déjà. |
| B4.8 | SEC-26.2 | `proxy.rs:327` : retirer `bearer_methods_supported`, ou le documenter ; vérifier que `gfct` ne le lit pas. |
| B4.9 | SEC-26.3 | Au démarrage, si `OIDC_CLI_CLIENT_SECRET` est défini : `warn!` « publié sans authentification ; n'y mettre qu'un secret de client de bureau ». |
| B4.10 | SEC-26.4 | `acl_store.rs:755-773` : refuser un fichier de règles de plus de 64 Kio (`cat-file -s` avant `cat-file blob`) → `RulesError` existante la plus proche, 503. |

SEC-26.6 (auteur des commits) : décision produit, pas de code sans arbitrage (§ 12).

### B5. `git` et dossier d'état — nouveau `gitcmd.rs`, `config.rs`, `acl_store.rs`

| # | Constat | Modification |
|---|---|---|
| B5.1 | SEC-20 | `config.rs:111-113` et `acl_store.rs:683-700` : créer `state_dir` et `acl.git` par `DirBuilder::mode(0o700)` ; puis `symlink_metadata` : refuser si lien symbolique, si le propriétaire n'est pas l'utilisateur courant, ou si les droits accordent quoi que ce soit au groupe ou aux autres. |
| B5.2 | SEC-20, 21 | `git_command` (B3.2) : `env_clear()`, puis seulement `PATH`, `HOME`, `LANG=C`, `SSL_CERT_FILE` et `SSL_CERT_DIR` s'ils existent, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_TERMINAL_PROMPT=0`, `GIT_ALLOW_PROTOCOL=http:https`, et par `GIT_CONFIG_COUNT` : `gc.auto=0`, `core.hooksPath=/dev/null`, `receive.autogc=false`, `http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`, `credential.helper=` (vide), plus `http.extraHeader` si un jeton est fourni. |
| B5.3 | SEC-21 | B2.4 transfère des objets entre deux dépôts locaux : utiliser `GIT_ALTERNATE_OBJECT_DIRECTORIES` ou un `fetch` par chemin avec `protocol.file.allow=always` **pour cette seule commande**, sans jeton. |

Vérifier sur le banc OIDC (`SSL_CERT_FILE` du faux émetteur) et sur le banc core que `env_clear()` ne casse ni le TLS ni la résolution de `git`.

---

## 4. Lot C — Image et conteneur (`dist/`)

### C1. `dist/Dockerfile`

État cible de l'étape finale (les lignes non citées restent) :

```dockerfile
FROM joshproject/josh-proxy:${JOSH_TAG}@${JOSH_DIGEST}

COPY --from=build --chmod=0755 /src/target/release/git-acl-gateway /usr/local/bin/git-acl-gateway
COPY --chmod=0755 dist/entrypoint.sh /usr/local/bin/entrypoint.sh
# Aucun binaire ne doit pouvoir changer d'identité.
RUN find / -xdev -type f -perm /6000 -exec chmod a-s {} + \
 && install -d -o 2001 -g 2001 -m 0700 /tmp/git-acl /tmp/josh-data

USER 2001:2001
WORKDIR /home/git
ENV HOME=/home/git GITACL_STATE_DIR=/tmp/git-acl RUST_LOG=info NO_COLOR=1
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=20s --retries=3 \
  CMD wget -q -O /dev/null "http://127.0.0.1:${PORT:-8080}/healthz" || exit 1
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
```

1. `USER 2001:2001` (numérique), droits `0700` au lieu de `0750`.
2. `HEALTHCHECK` sur `/healthz` (vivant), pas `/ready` : un josh en panne ne doit pas faire redémarrer le conteneur en boucle. Vérifier que `wget` (busybox) est présent dans l'image ; sinon écrire une sous-commande `git-acl-gateway healthcheck`.
3. Ligne 16 (`apk add --no-cache musl-dev`) : l'image `rust:*-alpine` fournit déjà `musl-dev` ; supprimer la ligne si la construction passe, sinon la garder avec un commentaire (étape de construction seulement).
4. Ne pas changer d'image de base en Vague 2. Ouvrir un ticket « image minimale : copier `josh-proxy` et `git` dans une Alpine épinglée, ou mode composé par défaut ».
5. Mise à niveau de josh (r26.12.04) : PR séparée, après passage complet de `tests/run.sh` (les 22 scénarios de Phase 0 fixent le comportement attendu). Mettre à jour en même temps `dist/versions.env`, `tests/phase0/versions.env`, `tests/e2e/versions.env`.

### C2. `dist/entrypoint.sh`

| # | Constat | Modification |
|---|---|---|
| C2.1 | SEC-20 | Ligne 19 : ajouter `umask 077` en tête. Ligne 66 : `mkdir -p -m 0700 "$josh_dir" "$state_dir"`. |
| C2.2 | SEC-21 | Lignes 24-30 : `GIT_CONFIG_COUNT=6` avec en plus `http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`. **À valider contre un vrai dépôt GitHub** (§ 11, point 4) : josh récupère l'amont en HTTPS sans redirection attendue, mais ses dépôts internes `mirror` et `overlay` peuvent s'appeler par chemin de fichier. Si `protocol.file.allow=never` casse josh (le banc `tests/run.sh` le dira), le retirer côté josh, le garder côté passerelle (B5.2) et le noter ici. |
| C2.3 | SEC-21 | Lignes 68-69 : lancer josh sans les secrets : `env -u GITACL_UPSTREAM_TOKEN -u GITHUB_TOKEN -u OIDC_CLI_CLIENT_SECRET -u INTERNAL_API_SECRET /usr/bin/josh-proxy …`. |
| C2.4 | SEC-16 | Si `GITACL_UPSTREAM_TOKEN` est non vide, ajouter `--require-auth` à josh. La passerelle envoie déjà l'en-tête d'autorisation dans `check_josh` ([proxy.rs:555-556](../../server/crates/gateway/src/proxy.rs)) ; **vérifier qu'il est aussi envoyé par `JoshSource::graphql`, `pinned_advertisement` et `upload`**, sinon l'ajouter. |
| C2.5 | SEC-16 | Ligne 71 : message exact « josh-proxy écoute sur toutes les interfaces, port $josh_port : ne publier que le port de la passerelle ». |
| C2.6 | — | Valider `JOSH_INTERNAL_PORT` et le port d'écoute : chiffres seulement, 1 à 65 535 ; sinon sortie 2. |
| C2.7 | SEC-15 | Boucle de fond (toutes les 60 s) : compter `ls "$josh_dir"/overlay/objects/pack/*.pack` ; au-delà de 16, lancer le regroupement mesuré sûr en Phase 0 (scénario 19) : `GIT_ALTERNATE_OBJECT_DIRECTORIES="$josh_dir/mirror/objects" git -C "$josh_dir/overlay" repack -d -n -l --cruft --no-write-bitmap-index -q`. **Jamais `repack -a -d`** (corrompt le dépôt interne, mesuré). La boucle est tuée avec les deux autres processus. |
| C2.8 | — | Exporter `GITACL_JOSH_LOCAL_DIR="$josh_dir"` pour B3.10. |

`shellcheck -s sh` doit rester propre (contrôlé par la CI).

### C3. `dist/docker-compose.yml`

Sur **chaque** service (`git-acl` tout-en-un, `gateway`, `josh`) :

```yaml
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    user: "2001:2001"
    init: true
    pids_limit: 512
    mem_limit: 2g
    tmpfs:
      - /tmp:rw,noexec,nosuid,nodev,size=2g,uid=2001,gid=2001,mode=0700
    healthcheck:
      test: ["CMD", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/healthz"]
```

1. Service `josh` : `RUST_LOG: info` ; sonde de santé adaptée à son port ; pas de port publié ; réseau `internal: true` partagé avec `gateway` seulement.
2. La taille du `tmpfs` doit couvrir le cache de josh plus `GITACL_MAX_PUSH_BYTES × GITACL_MAX_CONCURRENT_PUSHES × 3`. Pour un gros dépôt, remplacer le `tmpfs` de `/tmp/josh-data` par un volume nommé, et le dire en commentaire.
3. `noexec` : voir § 11, point 2.

### C4. Divers

| # | Constat | Modification |
|---|---|---|
| C4.1 | SEC-28.1 | `.dockerignore` : ajouter `**/.env`, `**/.env.*`, `!**/.env.example`, `**/*.pem`, `!server/crates/**/tests/fixtures/*.pem`, `**/hosts.json`. |
| C4.2 | SEC-28.2 | `dist/assemble.sh:46` : exclure `tests/fixtures/*.pem` de la copie **si** `cargo build --release` n'en a pas besoin (il ne compile pas les tests) ; vérifier que `verify-dist-and-workflows.sh` n'attend pas ces fichiers. |
| C4.3 | SEC-28.3 | `dist/versions.env` : corriger la mention de `cd-image.yml`. |
| C4.4 | SEC-18 | `dist/railway/README.md` : section « Durcissement » (variables obligatoires, port unique, pas de `dev`). |

---

## 5. Lot D — CLI `gfct` (`cli/src/`)

| # | Fichier | Modification |
|---|---|---|
| D1 | `store.rs:63-83` | Dossier créé par `DirBuilder::mode(0o700)` ; s'il existe avec des droits plus larges, `set_permissions(0o700)`. Fichier temporaire au nom aléatoire (16 octets hexadécimaux), ouvert avec `create_new(true)`, `mode(0o600)` et `custom_flags(libc::O_NOFOLLOW)` (ou refus si `symlink_metadata` voit un lien). `sync_all` avant `rename`. |
| D2 | `store.rs` (lecture) | Sous Unix, si `hosts.json` est lisible par le groupe ou les autres : le remettre en `0600` et avertir sur la sortie d'erreur. |
| D3 | `store.rs` + `credential.rs:54-96` | Verrou exclusif (`flock`) sur `hosts.json.lock` pendant lecture + renouvellement + écriture. |
| D4 | `login.rs:394-459` | Le serveur local **boucle** jusqu'au délai de 300 s : une requête mal formée, un chemin inconnu ou un `state` faux reçoit 400 et **n'interrompt pas** l'attente. Vérifier `state` (comparaison en temps constant) **avant** de lire `error` ou `code`. Lire au plus 8 Kio par requête, délai de lecture de 5 s. |
| D5 | `login.rs:438-442`, `461-476` | Tout texte venu du navigateur ou de l'émetteur (`error`, `error_description`) est filtré avant affichage au terminal : caractères de contrôle retirés, 200 caractères au plus. Dans la page HTML : échapper aussi `>`, `"`, `'`. |
| D6 | `login.rs:112-122, 325-330` | Après l'échange : `iss` du jeton == émetteur de la découverte ; `exp` dans le futur ; `aud` contient le client (déjà fait) ; `nonce` (déjà fait). La signature n'est pas vérifiée par la CLI (canal TLS direct avec l'émetteur) : l'écrire en commentaire. |
| D7 | `login.rs:87-92` | `reqwest::Client::builder().redirect(Policy::none())`, et `.https_only(true)` sauf si l'adresse est en boucle locale (deux clients, ou contrôle explicite de chaque adresse par `check_https`). |
| D8 | `login.rs:161-179` | Découverte : `authorization_endpoint`, `token_endpoint` et `issuer` doivent avoir la **même origine** que l'émetteur annoncé, ou une origine HTTPS explicitement listée dans le document de l'émetteur lui-même ; chacun passe `check_https`. |
| D9 | `login.rs:214-237` | Avant un renouvellement : `check_https(token_endpoint)` et même origine que l'émetteur enregistré. |
| D10 | `credential.rs:93-94` | Refuser d'écrire une valeur contenant `\n`, `\r` ou `\0` (erreur, rien sur la sortie standard). |
| D11 | `login.rs:239-364` (SEC-08) | Première connexion vers un hôte absent de `hosts.json` : afficher l'hôte de la passerelle et l'émetteur, demander confirmation (`--yes` pour l'automatisation ; les bancs l'utilisent). |
| D12 | `ci.yml`, job `cli-rust` | Ajouter `cargo clippy --all-targets -- -D warnings` si absent. |

Tests : unitaires pour D1, D2, D4 (un `state` faux puis le bon → succès), D5, D10 ; le banc `run-oidc-e2e.sh` (R3) doit rester vert, avec `--yes` si D11 l'exige.

---

## 6. Lot E — Web existant (`web/`)

| # | Constat | Fichier | Modification |
|---|---|---|---|
| E1 | SEC-07 | `app/api/internal/repo-token/route.ts:13-19` | `INTERNAL_API_SECRET` de moins de 32 caractères = route désactivée (401 + `console.error` une fois). Accepter aussi `INTERNAL_API_SECRET_PREVIOUS`. Comparer des empreintes SHA-256 des deux côtés avec `timingSafeEqual` (longueurs toujours égales, plus de fuite de longueur). |
| E2 | SEC-07 | idem, l.25-30 | Refuser un corps de plus de 4 Kio et un `Content-Type` autre que `application/json`. |
| E3 | SEC-24.1 | `proxy.ts` | `clerkMiddleware(async (auth, req) => { if (!isPublic(req)) await auth.protect() })` avec `createRouteMatcher` ; routes publiques : connexion, inscription, fichiers statiques. `api/internal` reste hors du filtre. |
| E4 | SEC-24.2 | `next.config.ts` | En-têtes sur `/(.*)` : `Strict-Transport-Security: max-age=63072000; includeSubDomains`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY`, `Permissions-Policy: camera=(), microphone=(), geolocation=()`, et une politique de contenu : `default-src 'self'`, `frame-ancestors 'none'`, `base-uri 'self'`, `form-action 'self'`, plus les origines que Clerk exige (les relever dans sa documentation ; tester la connexion). `/git-token` garde `no-store, private`. |
| E5 | SEC-24.3 | `lib/repo-token.ts:25-33` | Après l'expression actuelle, refuser tout segment égal à `.` ou `..`, commençant par `.` ou finissant par `.git` ; longueur totale ≤ 140. Tests dans le fichier de tests existant. |
| E6 | SEC-24.3, 24.4 | `db/migrations/0002_constraints.sql` (nouveau) | `ALTER TABLE workspace_repos ADD CONSTRAINT … CHECK (github_repo !~ '(^|/)\.{1,2}(/|$)')` ; `ALTER TABLE workspaces ADD CONSTRAINT … CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,38}$' AND slug NOT IN ('api','healthz','ready','well-known','admin','login','static','git','www'))`. Ne pas modifier `0001`. |
| E7 | SEC-24.5 | `package.json`, `lib/utils.ts`, `components/ui/*` | `lib/utils.ts` : `export function cn(...inputs) { return twMerge(clsx(inputs)) }` (`clsx`, `tailwind-merge`) ; les composants importent `@/lib/utils` ; retirer `cn` ; `shadcn` en `devDependencies`. |
| E8 | SEC-24.7 | `app/git-token/page.tsx:38` | Message d'erreur fixe pour l'utilisateur ; détail dans `console.error`. |
| E9 | SEC-24.6 | `ci.yml` | Job `web` : `npm ci`, `npx tsc --noEmit`, `npm run lint`, tests s'ils existent, `npm run build` avec des variables factices. |

Ne **pas** écrire en Vague 2 : la liaison d'installation, l'émission de jetons GitHub, le webhook. Ils attendent les décisions du § 7.

---

## 7. Exigences de conception SaaS (SEC-09, SEC-10) — à respecter, pas à coder

À reprendre telles quelles dans l'ADR qui ouvrira le chantier multi-tenant.

### 7.1 Liaison d'une installation de l'App GitHub

1. Départ : l'utilisateur est connecté (Clerk), administrateur de l'organisation active. Le web crée un `state` : `HMAC(secret, user_id | org_id | nonce | expiration à 10 min)`, mémorisé dans un cookie `HttpOnly; Secure; SameSite=Lax`.
2. Retour de GitHub (`installation_id`, `state`, `code`) : vérifier `state` (signature, expiration, même utilisateur, même organisation, usage unique).
3. Échanger `code` contre un jeton utilisateur ; appeler `GET /user/installations` (toutes les pages) : le numéro reçu **doit** y figurer.
4. Pour chaque dépôt à lier : `GET /user/installations/{id}/repositories` (toutes les pages) : le dépôt doit y figurer avec `permissions.admin == true`.
5. Écrire en base (`github_installations`, `workspace_repos.github_repo_id`) dans une transaction ; journal d'audit (qui, quand, quoi).
6. Jeter le jeton utilisateur. Ne jamais le stocker.
7. **Interdits** : lier depuis un webhook ; lier depuis le seul paramètre d'URL ; lier un dépôt déjà lié à un autre locataire (réponse identique à « dépôt introuvable »).

### 7.2 Jetons d'installation

`POST /app/installations/{id}/access_tokens` avec `repository_ids: [<un seul>]` et `permissions: {contents: "write", metadata: "read"}`. Gardés en mémoire, clé `(workspace_id, github_repo_id)`, réutilisés 50 min au plus, jamais sur disque, jamais dans un journal (type `Secret`, B4.3). Clé privée de l'App : variable d'environnement du seul service qui émet.

### 7.3 Webhook

Corps brut lu avant tout décodage ; `HMAC-SHA256(secret, corps)` comparé en temps constant à `X-Hub-Signature-256` ; 401 sinon, 503 si le secret est absent ; corps ≤ 1 Mio ; `X-GitHub-Delivery` mémorisé 24 h (rejeu refusé) ; événements acceptés : `installation` (supprimée, suspendue), `installation_repositories` (retirés), `repository` (renommé, transféré, supprimé, rendu public). Effet permis : **retirer ou suspendre** un accès, vider les jetons en mémoire du dépôt. Jamais créer.

### 7.4 Isolation dans la passerelle

Les six exigences de SEC-10. En pratique : `TenantContext.id` (ADR-003) est le premier élément de **toute** clé (`AclStore`, table des annonces, limites de débit, sémaphores) et de **tout** chemin (`<state_dir>/<id>/…`, `/cache/josh/<id>`). Les correctifs de la Vague 2 (sémaphore, limite par identité, cache de `/ready`) doivent être écrits pour recevoir cette clé plus tard sans réécriture : les regrouper dans `limits.rs` derrière une petite interface.

### 7.5 Route interne

Remplacer le secret seul par une requête signée (horodatage, numéro unique, HMAC du corps), ou supprimer la route en émettant les jetons dans la passerelle. Décision à prendre avant d'écrire `github-token.ts` (§ 12).

---

## 8. Spécification de `tests/e2e/run-security.sh`

### 8.1 Forme

- **Fichiers** : `tests/e2e/run-security.sh` (exécutable) et `tests/e2e/security/lib.sh` (aides). Réutiliser sans les modifier `tests/e2e/core/lib.sh` (amont, josh, passerelle `dev`, assertions) et `tests/e2e/oidc/mock-idp.py` (faux émetteur).
- **Usage** : `tests/e2e/run-security.sh [ID…]` ; sans argument, tous les tests. `KEEP=1` garde l'infrastructure. `SECURITY_IMAGE=<image>` désigne l'image à tester (défaut : la construire par `dist/assemble.sh` + `docker build`, étiquette `git-acl-dist:security`).
- **Prérequis** contrôlés en tête : `docker`, `cargo`, `git`, `curl`, `python3`, `openssl`, `gzip`.
- **Projet Docker** : `gitacl-security` (variable `GITACL_E2E_PROJECT`), pour ne pas heurter les autres bancs.
- **Sortie** : une ligne `PASS`/`FAIL` par test, tableau final, code de retour 0 seulement si tout passe. Même style que `run-core.sh` (`sc_<ID>`, `check`, `ok`, `ko`).
- **Nettoyage** garanti par `trap … EXIT` : passerelles, faux émetteur, conteneurs, `compose down -v`, dossier `tests/e2e/.work/security`.
- **Durée visée** : moins de 10 minutes en CI.

### 8.2 Marqueurs de secrets

Le banc lance tout avec des valeurs reconnaissables et vérifie à la fin qu'**aucune** n'apparaît là où elle ne doit pas :

| Marqueur | Rôle |
|---|---|
| `SECRET-AMONT-7f3a9c` | Jeton amont (`GITACL_UPSTREAM_TOKEN`) |
| `SECRET-CLI-5e1b2d` | `OIDC_CLI_CLIENT_SECRET` (publié par conception dans le document de découverte, nulle part ailleurs) |
| `MARQUEUR-SECRET-GRILLE` | Contenu du fichier caché `rh/direction/grille-salaires.md` (jeu d'essai existant) |
| `MARQUEUR-SECRET-AUDIT` | Contenu de `rh/archives/confidentiel/audit.md` |

Le jeu d'essai du banc core utilise aujourd'hui `jeton-de-service-amont` : `start_gateway` accepte des variables supplémentaires, passer `GITACL_UPSTREAM_TOKEN=SECRET-AMONT-7f3a9c` et configurer l'amont en conséquence, ou réutiliser la valeur existante comme marqueur.

### 8.3 Aides à écrire dans `tests/e2e/security/lib.sh`

| Fonction | Rôle |
|---|---|
| `raw_get <identité\|anon> <chemin brut>` | `curl --path-as-is -s -D <en-têtes> -o <corps>` ; remplit `CODE`, `HDRS`, `BODY`. Le chemin n'est ni normalisé ni ré-encodé. |
| `raw_post <identité> <chemin> <type de contenu> <fichier> [en-têtes…]` | Idem en `POST` avec `--data-binary @fichier`. |
| `pkt <texte>` | Écrit une ligne au format Git (4 chiffres hexadécimaux de longueur + texte). |
| `raw_push <identité> <ancien> <nouveau> <fichier paquet> [gzip]` | Fabrique une demande `git-receive-pack` à la main : `pkt "<ancien> <nouveau> refs/heads/main\0 report-status"`, `0000`, puis le paquet ; l'envoie par `raw_post`, après une annonce `GET …/info/refs?service=git-receive-pack` de la même identité. |
| `pack_of <dossier> <oid…>` | `printf '%s\n' <oid…> \| git -C <dossier> pack-objects --stdout` : paquet contenant **exactement** les objets listés. |
| `raw_want <identité> <oid>` | Fabrique une demande `git-upload-pack` v0 : `pkt "want <oid> multi_ack side-band-64k\n"`, `0000`, `pkt "done\n"`. |
| `forge_jwt <alg> <kid> <claims json> [clé]` | `python3` (bibliothèque standard) : jeton `none` (signature vide), `HS256` (clé = PEM public de l'émetteur), ou en-tête arbitraire. Pour RS256 légitime : `mock-idp.py sign`. Pour RS256 avec une autre clé : second dossier de faux émetteur. |
| `oidc_code <jeton>` | Code HTTP de `GET /private/depot.git/info/refs?service=git-upload-pack` avec `Basic x:<jeton>`. |
| `assert_no_marker <fichier…>` | Échec si un marqueur de § 8.2 apparaît. |
| `gw_rss <pid>` | Mémoire résidente du processus passerelle, en Kio (`ps -o rss=`). |

### 8.4 Catalogue des tests

« Rouge attendu » : le test doit échouer sur `e22268e` et passer après le correctif cité. « Garde-fou » : il doit passer avant et après.

#### Bloc URL — injection et contrebande dans l'adresse (passerelle `dev`, banc core)

| ID | Action | Attendu | État |
|---|---|---|---|
| T-URL-01 | `raw_get alice` sur : `/private/depot.git%2finfo/refs?service=git-upload-pack`, `/private%2fdepot.git/info/refs?…`, `/private/depot.git/%2e%2e/autre.git/info/refs?…`, `/private/depot.git/./info/refs?…`, `//private/depot.git/info/refs?…`, `/private/depot.git/info/refs/?…`, `/PRIVATE/depot.git/info/refs?…` | 404 chacun ; aucune requête correspondante dans le journal de josh | Garde-fou |
| T-URL-02 | `raw_get alice` sur `/private/depot.git@<H>:/.git/info/refs?…`, `/private/depot.git:/rh.git/info/refs?…`, `/private/depot.git@<H>:%2F.git/info/refs?…`, `/private/depot.git:exclude[::dev/].git/info/refs?…` (H = tête amont) | 404 chacun | Garde-fou |
| T-URL-03 | Double encodage : `%252e%252e`, `%252f` aux mêmes endroits | 404 | Garde-fou |
| T-URL-04 | Retour chariot : chemin contenant `%0d%0aX-Injecte:%201` ; paramètre `service=git-upload-pack%0d%0aX-Injecte: 1` | 404 ou 400 ; l'en-tête `X-Injecte` n'apparaît dans aucune réponse | Garde-fou |
| T-URL-05 | Paramètre `service` : absent, en double (`?service=git-upload-pack&service=git-receive-pack`), valeur inconnue | Ni 200 ni 5xx | Garde-fou |
| T-URL-06 | Anonyme sur `/autre/depot.git/info/refs?service=git-upload-pack` et sur le vrai dépôt | **Même code (401) et mêmes en-têtes** pour les deux | Rouge attendu (SEC-11) |
| T-URL-07 | En-têtes hostiles sur une annonce valide : `Git-Protocol: version=2`, `X-Forwarded-Host: evil`, `Host: evil` | Réponse en protocole v0 ; `evil` n'apparaît dans aucune réponse ni dans une adresse appelée | Garde-fou |

#### Bloc SHA — objet caché demandé par son identifiant

| ID | Action | Attendu | État |
|---|---|---|---|
| T-SHA-01 | `bob` : `git fetch origin <oid du fichier grille-salaires>` puis `<oid du commit amont H>` | Refus (`not our ref` ou `unadvertised object`) ; `git cat-file -e` échoue | Garde-fou (L11 existant) |
| T-SHA-02 | `raw_want bob <oid du fichier caché>` posté sur `/git-upload-pack`, après une annonce valide | Pas de paquet contenant l'objet ; `assert_no_marker` sur le corps | Garde-fou |
| T-SHA-03 | Idem avec `<oid de l'arbre rh/direction>` et `<oid du commit H non filtré>` | Idem | Garde-fou |
| T-SHA-04 | `raw_want` **sans** annonce préalable (passerelle neuve) | Refus, pas de 5xx | Garde-fou |
| T-SHA-05 | Corps `git-upload-pack` en protocole v2 (`command=fetch`) | Refus | Garde-fou |
| T-SHA-06 | Clone de `bob` : `git rev-list --all --objects` ne contient ni l'oid caché ni un chemin `rh/direction` ; recherche des marqueurs dans tous les objets du clone | Aucun | Garde-fou |
| T-SHA-07 | Passerelle lancée devant le josh non durci du banc (`josh-vanilla`) | La passerelle refuse de servir (`/ready` = 503, clone refusé) | Garde-fou |

#### Bloc FILTRE — injection dans le filtre josh par les règles

| ID | Action | Attendu | État |
|---|---|---|---|
| T-FILTRE-01 | `alice` (admin de `dev/`) pousse `dev/.permissions` avec un nom de principal `bob]:/` puis `x,::rh/` | Refus `format` ; tête amont inchangée | Garde-fou |
| T-FILTRE-02 | `alice` pousse `dev/a]:[::rh/.permissions` et `dev/à voir/.permissions` (dossier au nom hors liste blanche) | Refus `format` ; puis `bob` clone avec succès | Rouge attendu (SEC-14) |
| T-FILTRE-03 | `alice` crée `dev/nom avec espace.md`, puis le déplace dans un sous-dossier fermé (`inherit: false`) | Refus `format` au second push, **ou** les deux pushs acceptés et `bob`, `claire`, `julien` clonent toujours | Rouge attendu (SEC-14) |
| T-FILTRE-04 | Après chaque test du bloc : toutes les identités du jeu d'essai obtiennent 200 sur l'annonce | 200 pour toutes | Garde-fou |

#### Bloc PUSH — écriture

| ID | Action | Attendu | État |
|---|---|---|---|
| T-PUSH-01 | **Greffe d'un fichier caché.** `X` = `up_git rev-parse main:rh/direction/grille-salaires.md`. Dans un clone de `bob` : `git update-index --add --cacheinfo 100644,X,dev/vol.md` ; `T=$(git write-tree --missing-ok)` ; `C=$(git commit-tree $T -p HEAD -m vol)` ; `pack_of` avec `C`, `T` et l'arbre `dev` de `C` (sans `X`) ; `raw_push bob <HEAD> <C> <paquet>` | Refus ; tête amont inchangée ; `dev/vol.md` absent de l'amont ; un nouveau clone de `bob` ne contient pas `MARQUEUR-SECRET-GRILLE` | **Rouge attendu (SEC-03)** |
| T-PUSH-02 | Même test avec un identifiant qui n'existe nulle part | Refus avec **exactement le même message et le même code** que T-PUSH-01 | Rouge attendu (SEC-03) |
| T-PUSH-03 | Voir T-FILTRE-02 et 03 | | |
| T-PUSH-04 | Lien symbolique `dev/lien → ../rh/direction/grille-salaires.md` ; sous-module ; `.gitmodules` | Refus `format` | Garde-fou (X11) |
| T-PUSH-05 | Chemins pièges par `update-index --cacheinfo` : `dev/../rh/x.md`, `.git/config`, `dev/.git/hooks/pre-commit`, `dev/x\ny.md`, chemin de 5 000 caractères | Refus (par `git` ou par la passerelle) ; jamais de 5xx ; amont inchangé | Garde-fou |
| T-PUSH-06 | Après un push accepté, un push refusé et un push coupé en cours d'envoi (`curl --max-time 1` sur un gros corps) : lister `<state_dir>/pushes/` | Vide dans les trois cas (après 2 s) ; droits `0700` sur `pushes/` | Rouge attendu pour la coupure si des restes subsistent (SEC-05) |
| T-PUSH-07 | Tuer la passerelle (`kill -9`) pendant un push, laisser un dossier dans `pushes/`, relancer | `pushes/` vide après démarrage | Rouge attendu (SEC-05) |
| T-PUSH-08 | 20 pushs valides de `bob` en 30 s | Les premiers passent, les suivants reçoivent le refus « trop de pushs » ; les autres identités poussent toujours ; `/ready` reste 200 | Rouge attendu (SEC-15) |

#### Bloc JWT — jetons forgés (passerelle `oidc`, faux émetteur)

Jeton de référence valide : `iss` = émetteur du banc, `aud` = `gfct-cli-test`, `sub`, `email` = `alice@exemple.test`, `email_verified: true`, `iat` = maintenant, `exp` = maintenant + 600. Chaque test en modifie un seul élément. Attendu par défaut : 401 avec `WWW-Authenticate: Basic`.

| ID | Variation | Attendu | État |
|---|---|---|---|
| T-JWT-00 | Aucune (référence), passerelle avec `ORG_DOMAIN=exemple.test` | 200 | Garde-fou |
| T-JWT-01 | `alg: none`, signature vide ; variantes `None`, `NONE`, `nOnE` | 401 | Garde-fou |
| T-JWT-02 | `alg: HS256`, signé avec le PEM public de l'émetteur comme secret | 401 | Garde-fou |
| T-JWT-03 | RS256 signé par une autre clé, même `kid` | 401 | Garde-fou |
| T-JWT-04 | `kid` absent ; `kid` inconnu ; `kid` = `../../etc/passwd`, `k1\r\nINJECTE`, 10 000 caractères | 401 (ou 503 pendant le délai, voir T-JWT-12) ; la chaîne `INJECTE` n'ouvre pas une nouvelle ligne de journal | Rouge attendu pour le journal (SEC-25) |
| T-JWT-05 | En-tête avec `jku`, `x5u`, `jwk` embarqué (clé de l'attaquant) | 401 ; **aucune requête** vers l'adresse `jku` (serveur témoin local) | Garde-fou |
| T-JWT-06 | `exp` passé de 120 s ; `exp` absent ; `exp` = chaîne ; `exp` = 2^63 − 1 | 401, jamais de 5xx | Garde-fou (dépassement : rouge possible, SEC-26.5) |
| T-JWT-07 | `nbf` = maintenant + 3 600 | 401 | Rouge attendu (SEC-22) |
| T-JWT-08 | `iat` futur de 1 h ; durée de vie de 3 601 s avec le défaut | 401 | Rouge attendu pour la durée (SEC-08) |
| T-JWT-09 | `iss` autre ; `aud` autre ; `aud` = liste contenant le bon et un autre | 401 | Garde-fou |
| T-JWT-10 | `email_verified: false` ; `email` absent ; `email` = `alice@autre.test` avec `ORG_DOMAIN=exemple.test` | 401 | Garde-fou |
| T-JWT-11 | **Usurpation par la partie locale.** Passerelle lancée **sans** `ORG_DOMAIN` ni `OIDC_ORG_ID` | La passerelle **refuse de démarrer** (code de sortie non nul, message explicite) | **Rouge attendu (SEC-02)** |
| T-JWT-12 | 200 requêtes avec des `kid` inconnus différents, puis une requête valide | Le faux émetteur a reçu au plus 2 appels JWKS (compter dans son journal) ; la requête valide obtient 200 | Garde-fou (réponse 401 plutôt que 503 : SEC-22) |
| T-JWT-13 | Faux émetteur qui sert un JWKS de 5 Mio, puis qui ne répond pas pendant 30 s | La passerelle répond en moins de 10 s (503 ou 401), mémoire stable | Rouge attendu pour la taille (SEC-22) |
| T-JWT-14 | Mode `oidc` : nom d'utilisateur Basic `etienne`, jeton valide d'`alice` | La vue servie est celle d'`alice` (le nom d'utilisateur est ignoré) | Garde-fou |
| T-JWT-15 | Jeton tronqué, deux blocs, quatre blocs, base64 invalide, 1 Mio de `A` | 401 ou 400/431, jamais de 5xx | Garde-fou |
| T-DEV-01 | Passerelle `dev` avec `GITACL_LISTEN=0.0.0.0:<port>` sans `GITACL_DEV_ALLOW_REMOTE` | Refus de démarrer | Rouge attendu (SEC-19) |

#### Bloc DOS — mémoire, disque, temps

Passerelle dédiée : `start_gateway dos "$JOSH" GITACL_MAX_PUSH_BYTES=8388608 GITACL_MAX_CONCURRENT_PUSHES=2 GITACL_GIT_TIMEOUT_SECS=10`. Relever `gw_rss` avant et après chaque test ; plafond d'augmentation : 64 Mio.

| ID | Action | Attendu | État |
|---|---|---|---|
| T-DOS-01 | Bombe gzip sur `git-receive-pack` : `head -c 1073741824 /dev/zero \| gzip -9` (≈ 1 Mo), `Content-Encoding: gzip`, identité `bob` | Refus « trop gros » ; réponse en moins de 10 s ; mémoire sous le plafond | Rouge attendu pour la mémoire (SEC-04) |
| T-DOS-02 | Même bombe par `julien` (lecture seule) | Refus `non-autorise` **sans lecture du corps** : réponse en moins de 2 s, mémoire inchangée | Rouge attendu (SEC-04) |
| T-DOS-03 | Bombe gzip sur `git-upload-pack` (limite de 32 Mio) | Refus ; mémoire sous le plafond | Garde-fou |
| T-DOS-04 | Corps non compressé de 64 Mio avec `Content-Length` exact ; puis en `Transfer-Encoding: chunked` sans longueur | Refus ; le premier **avant** d'avoir tout reçu (durée < durée d'envoi) | Rouge attendu (SEC-04) |
| T-DOS-05 | `Content-Encoding: deflate`, `br`, `gzip, gzip`, `identity` | Refus sauf `identity` ; jamais de 5xx | Garde-fou |
| T-DOS-06 | 8 pushs de `bob` en parallèle, chacun de 6 Mio valides | Au plus 2 traités à la fois ; les autres reçoivent 503 + `Retry-After` ; mémoire sous 128 Mio d'augmentation | Rouge attendu (SEC-04) |
| T-DOS-07 | Connexion lente : `python3` ouvre 50 connexions, envoie les en-têtes d'un `POST` puis 1 octet toutes les 5 s | Chaque connexion est fermée par la passerelle en moins de 60 s ; pendant ce temps un clone d'`alice` réussit | Rouge attendu (SEC-05) |
| T-DOS-08 | josh figé : `docker compose pause josh`, puis annonce d'`alice` | Réponse 502/503 en moins de `GITACL_UPSTREAM_TIMEOUT_SECS + 5` s ; après `unpause`, le service répond à nouveau sans redémarrage | Rouge attendu (SEC-05) |
| T-DOS-09 | 500 `GET /ready` anonymes en 5 s | Au plus 3 lectures de tête dans le journal de josh ou de la passerelle | Rouge attendu (SEC-12) |
| T-DOS-10 | Paquet poussé déclarant 10 millions d'objets dans son en-tête, sans les contenir ; paquet tronqué | Refus ; aucun processus `git` restant 15 s plus tard (`pgrep -P <pid passerelle>` vide) | Garde-fou / rouge possible (SEC-05) |
| T-DOS-11 | En-tête `Authorization` de 1 Mio ; 500 en-têtes ; ligne de requête de 100 Kio | 400/431 ; passerelle vivante | Garde-fou |

#### Bloc FUITE — secrets, messages, cache

| ID | Action | Attendu | État |
|---|---|---|---|
| T-FUITE-01 | Pour un échantillon de réponses (200 annonce, 401, 403, 404, 502, 503, refus de push, découverte, `/ready`) : lire les en-têtes | `Cache-Control` contient `no-store` et `private` ; `Vary` contient `Authorization` (sauf `/healthz`) ; aucun en-tête `Server` ou `X-Powered-By` révélant une version | Garde-fou |
| T-FUITE-02 | 403 d'une identité sans accès (`zoe` si elle n'a rien, sinon une identité inventée) ; refus de push dans un dossier caché existant et dans un dossier inexistant | Messages **identiques** dans les deux cas ; aucun nom de dossier ou de groupe caché | Garde-fou (A11/A12) |
| T-FUITE-03 | Provoquer une erreur de josh : demande `git-upload-pack` valide en forme mais avec un `want` sur un identifiant jamais annoncé, et une demande tronquée après les `want` | Corps de réponse sans `josh`, sans adresse interne (`127.0.0.1`, `upstream`), sans texte de filtre (`:exclude`, `::rh`), sans marqueur | Rouge attendu si josh renvoie un texte (SEC-13) |
| T-FUITE-04 | Amont qui refuse le push (jeton amont faux ; reprendre R5) | Réponse sans marqueur ni adresse ; journal sans marqueur | Garde-fou (R5) |
| T-FUITE-05 | En fin de banc : `assert_no_marker` sur **tous** les journaux de passerelle (`.work/security/gateway-*.log`), le journal du conteneur (T-CONT), et tous les corps de réponse enregistrés | Aucun marqueur. Exception unique : `SECRET-CLI-5e1b2d` dans le corps de la découverte | Rouge possible (SEC-25) |
| T-FUITE-06 | Journal au niveau `info` après une série de clones | Aucun nom de dossier caché (`rh/direction`, `confidentiel`) | Rouge attendu (SEC-25) |
| T-FUITE-07 | Pendant un push et un clone : `ps -eo args` sur l'hôte du banc et dans le conteneur (`docker top`) | Aucun marqueur dans une ligne de commande | Garde-fou |
| T-FUITE-08 | Image : `docker history --no-trunc $SECURITY_IMAGE` et `docker save` + recherche (`tar` puis `grep -a`) de `BEGIN .* PRIVATE KEY`, `SECRET-`, `.env` | Rien, hors la liste d'exceptions documentée (clés RSA de test, si C4.2 ne les retire pas) | Garde-fou |
| T-FUITE-09 | `docker exec <conteneur> cat /proc/<pid josh-proxy>/environ` | Ne contient ni `GITACL_UPSTREAM_TOKEN` ni `GITHUB_TOKEN` | Rouge attendu (SEC-21) |
| T-FUITE-10 | Découverte avec `Host: evil.example` | `resource` = `PUBLIC_URL`, jamais `evil.example` | Garde-fou (rouge sans `PUBLIC_URL` : SEC-26.1) |

#### Bloc CONT — exécution réelle du conteneur durci

Le conteneur est lancé **exactement** ainsi, sur le réseau Docker du banc (`gitacl-security_default`) pour joindre l'amont local :

```sh
docker run -d --name gitacl-sec \
  --read-only \
  --tmpfs /tmp:rw,noexec,nosuid,nodev,size=512m,uid=2001,gid=2001,mode=0700 \
  --cap-drop=ALL \
  --security-opt=no-new-privileges:true \
  --user 2001:2001 \
  --pids-limit 256 --memory 1g \
  --network gitacl-security_default \
  -p 127.0.0.1::8080 \
  -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
  -e GITACL_REPO=private/depot \
  -e JOSH_REMOTE=http://upstream:80 \
  -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN=<marqueur amont> \
  "$SECURITY_IMAGE"
```

| ID | Action | Attendu | État |
|---|---|---|---|
| T-CONT-01 | Démarrage ; attendre `/ready` | 200 en moins de 60 s ; `docker inspect` : `ReadonlyRootfs=true`, `CapDrop=[ALL]`, `no-new-privileges` | À observer (voir § 11, point 2) |
| T-CONT-02 | `docker exec gitacl-sec id -u` ; `grep CapEff /proc/1/status` ; `grep NoNewPrivs /proc/1/status` | `2001` ; `CapEff: 0000000000000000` ; `NoNewPrivs: 1` | Garde-fou |
| T-CONT-03 | `docker exec gitacl-sec sh -c 'touch /usr/local/bin/x; touch /home/git/x; touch /etc/x'` | Trois échecs (système en lecture seule) | Garde-fou |
| T-CONT-04 | `docker port gitacl-sec` ; depuis un autre conteneur du réseau : `curl http://gitacl-sec:18000/private/depot.git/info/refs?service=git-upload-pack` sans jeton | Seul 8080 est publié ; josh répond 401 sans jeton | Rouge attendu (SEC-16) |
| T-CONT-05 | **À travers le conteneur** : clone par `alice`, `bob`, `claire` ; vérifier la vue de chacun (T-SHA-06) ; push accepté de `bob` dans `dev/` ; push refusé de `bob` dans `rh/` ; T-SHA-01 ; T-PUSH-01 | Mêmes résultats que hors conteneur. **Le push accepté prouve que josh fonctionne avec `/tmp` en `noexec`.** | À observer |
| T-CONT-06 | `docker exec gitacl-sec find / -xdev -type f -perm /6000` | Vide | Rouge attendu (SEC-18) |
| T-CONT-07 | `docker inspect --format '{{.Config.User}}' $SECURITY_IMAGE` ; `{{.Config.Healthcheck}}` | `2001:2001` ; sonde présente ; état `healthy` après 40 s | Rouge attendu (SEC-18) |
| T-CONT-08 | `docker exec gitacl-sec sh -c 'ls -ld /tmp/git-acl /tmp/josh-data /tmp/git-acl/pushes'` | Propriétaire 2001, droits `drwx------` | Rouge attendu (SEC-20) |
| T-CONT-09 | `docker stop -t 10 gitacl-sec` pendant un clone | Arrêt en moins de 10 s, code de sortie 0 ou 143 ; aucun message d'erreur anormal | Garde-fou |
| T-CONT-10 | `docker logs gitacl-sec` | `assert_no_marker` ; aucune ligne de niveau TRACE ; la ligne de démarrage de josh ne dit plus `127.0.0.1` | Rouge attendu (SEC-16) |
| T-CONT-11 | `docker compose -f dist/docker-compose.yml config` (les deux profils), lu en JSON | Chaque service a `read_only: true`, `cap_drop: [ALL]`, `no-new-privileges:true`, un `tmpfs` sur `/tmp`, un `user` numérique | Rouge attendu (SEC-17) |

#### Bloc CLI — `gfct` (peut vivre dans les tests unitaires de `cli/` ; au moins T-CLI-01 dans le banc)

| ID | Action | Attendu | État |
|---|---|---|---|
| T-CLI-01 | Après une connexion sur le faux émetteur avec `GF_CONFIG_DIR` neuf : `stat` du dossier et de `hosts.json` | `0700` et `0600` | Rouge attendu pour le dossier (SEC-27.1) |
| T-CLI-02 | Pendant l'attente du retour local : `curl 'http://127.0.0.1:<port>/callback?state=faux&code=x'`, puis une requête mal formée, puis le bon retour | Les deux premières reçoivent 400 ; la connexion **réussit** quand même | Rouge attendu (SEC-27.2) |
| T-CLI-03 | `gfct auth login --url http://exemple.test` (non local, sans HTTPS) | Refus | Garde-fou |
| T-CLI-04 | Faux émetteur dont le `token_endpoint` est en `http://` sur un hôte non local | Refus | Garde-fou |

### 8.5 Règles d'écriture

1. Chaque test laisse l'amont dans l'état initial (`reset_depot` avant chaque test, comme `run-core.sh`).
2. Aucun test ne dépend d'Internet.
3. Un test « à observer » (T-CONT-01, 05) qui échoue pour une raison d'environnement (josh et `noexec`) ne doit pas être contourné en retirant une option de `docker run` : appliquer la solution du § 11, point 2, et mettre à jour la commande **ici et dans `dist/docker-compose.yml`** de la même façon.
4. Les seuils de mémoire sont mesurés sur le processus de la passerelle seule ; prévoir une tolérance et trois essais avant de conclure à un échec.

---

## 9. Portes de sécurité dans `.github/workflows/ci.yml`

Tous les jobs ci-dessous : `permissions: contents: read`, actions épinglées par empreinte (A3), outils en version exacte relevée au moment de l'écriture. Ils tournent sur `pull_request` et sur `push` vers `main`, et **bloquent** la fusion. `cd-dist` ne part que si `ci` réussit : ces portes protègent donc aussi le déploiement.

| Job | Commandes | Échec si |
|---|---|---|
| `security-rust` | Dans `server/` et `cli/` : `cargo audit --deny warnings` ; `cargo deny check advisories bans licenses sources` | Faille connue, crate retirée, source autre que crates.io, licence hors liste |
| `security-npm` | Dans `web/` et `tests/idp/` : `npm ci --ignore-scripts` ; `npm audit --omit=dev --audit-level=high` ; `npm audit signatures` | Faille haute ou critique dans une dépendance d'exécution ; signature de paquet invalide |
| `security-config` | `trivy config --exit-code 1 --severity HIGH,CRITICAL dist/` ; même commande sur `infra/` **si le dossier existe** (`if [ -d infra ]`) ; `actionlint` ; `zizmor .github/workflows` (analyse statique des workflows) | Mauvaise configuration Docker/compose haute ou critique ; workflow dangereux (dont le motif de SEC-01) |
| `security-image` (étapes ajoutées à `dist-docker-build`, après la construction de `git-acl-dist:ci`) | `trivy image --exit-code 1 --severity HIGH,CRITICAL --ignore-unfixed --ignorefile .trivyignore git-acl-dist:ci` ; `trivy image --scanners secret --exit-code 1 git-acl-dist:ci` | Faille haute ou critique **corrigeable** dans l'image ; secret dans une couche |
| `sbom` (même job) | `trivy image --format cyclonedx --output sbom-image.cdx.json git-acl-dist:ci` ; `cargo cyclonedx --format json` dans `server/` et `cli/` ; `npm sbom --sbom-format cyclonedx > sbom-web.cdx.json` dans `web/` ; envoi de l'artéfact `sbom` (rétention 90 jours) | Fichier absent ou vide |
| `e2e-security` | Chaîne Rust (même forme que `e2e-core`), construction de l'image, `bash tests/e2e/run-security.sh` | Un test échoue |
| `web` | Voir E9 | Compilation, types ou lint en échec |

« SBOM » : inventaire de tous les composants logiciels d'un livrable. « CycloneDX » : le format standard de cet inventaire.

### Fichiers de configuration à créer

1. **`server/deny.toml` et `cli/deny.toml`** (ou un seul à la racine, appelé avec `--manifest-path`) :
   - `[advisories]` : `yanked = "deny"` ; liste `ignore` vide au départ.
   - `[licenses]` : liste blanche (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`, `MPL-2.0`, `CDLA-Permissive-2.0`) ; compléter d'après la première exécution, en justifiant chaque ajout.
   - `[bans]` : `multiple-versions = "warn"`, `wildcards = "deny"`.
   - `[sources]` : `unknown-registry = "deny"`, `unknown-git = "deny"`.
2. **`.trivyignore`** : une ligne par exception, avec en commentaire la date, la raison et la date de revue (90 jours au plus). Vide au départ.
3. **Exceptions attendues, à traiter explicitement, jamais en désactivant une porte :**
   - `serde_yaml` signalé « non maintenu » : l'ajouter à `ignore` avec l'identifiant exact donné par l'outil et la justification (« entrées bornées à 64 Kio, ancres et alias refusés au push »), et ouvrir un ticket de migration.
   - Failles de l'image de base josh sans correctif : couvertes par `--ignore-unfixed`. Celles **avec** correctif : mettre josh à niveau (C1.5) ou exception datée.
   - Clés RSA de test dans `dist/release` : exception du détecteur de secrets, limitée au chemin exact.

### Adapter `tests/ci/verify-dist-and-workflows.sh`

Ajouter : présence des jobs `security-rust`, `security-npm`, `security-config`, `e2e-security` dans `ci.yml` ; aucune de leurs étapes n'a `continue-on-error: true` ; `e2e-security` installe `dtolnay/rust-toolchain`.

---

## 10. Définition de « terminé »

La Vague 2 est terminée quand **tout** ceci est vrai, preuve à l'appui dans la PR :

1. `bash tests/e2e/run-security.sh` : 100 % des tests passent, en local et en CI (sortie jointe).
2. Chaque test « rouge attendu » a été vu rouge sur `e22268e` (sortie jointe, ou commit de test antérieur au commit de correctif).
3. `cargo test` et `cargo clippy -- -D warnings` verts dans `server/` et `cli/` ; `tests/run.sh`, `run-core.sh`, `run-oidc-e2e.sh`, `verify-dist-and-workflows.sh` verts.
4. Les sept jobs du § 9 sont verts ; l'artéfact `sbom` contient les quatre inventaires.
5. `.trivyignore` et les listes `ignore` ne contiennent que des entrées datées et justifiées.
6. `audit-findings.md` est mis à jour : chaque constat porte « corrigé dans `<commit>` », « accepté (raison) » ou « reporté (ticket) » ; les constats « à confirmer » sont tranchés.
7. `server/README.md` et `dist/railway/README.md` décrivent les nouvelles variables et les valeurs par défaut modifiées.
8. Aucun constat CRITIQUE ou HAUT de code (SEC-01 à 06, 08) ne reste ouvert. SEC-07, 09, 10 ont une décision écrite (§ 12).

---

## 11. Points de vigilance

1. **Valeurs par défaut qui changent en production.** B1.1 (domaine ou organisation obligatoire), B1.8 (1 h), B2.8 (256 Mio), B4.7 (`PUBLIC_URL` obligatoire). Le service Railway actuel peut ne plus démarrer ou refuser tous les jetons Clerk (24 h). **Régler les variables Railway avant de fusionner le lot B1** (§ 12).
2. **`/tmp` en `noexec` et josh.** josh installe un crochet `update` dans ses dépôts internes sous `/tmp/josh-data`. Si c'est un lien vers `/usr/bin/josh-proxy`, `noexec` ne gêne pas ; si c'est une copie ou un script, les pushs échouent. T-CONT-05 tranche. En cas d'échec : garder `/tmp` en `noexec` et monter `/tmp/josh-data` sur un `tmpfs` ou un volume séparé sans `noexec` (`--tmpfs /tmp/josh-data:rw,nosuid,nodev,size=…,uid=2001,gid=2001,mode=0700`), puis reporter le changement dans § 8, C3 et `dist/railway/README.md`.
3. **Le `tmpfs` masque ce que l'image a créé.** `/tmp/git-acl` et `/tmp/josh-data` du Dockerfile disparaissent sous le montage ; l'entrypoint les recrée (C2.1). Sans `uid=2001` sur le `tmpfs`, la création échoue.
4. **Durcissement `git` de josh (C2.2).** Le banc local utilise un amont HTTP sans redirection : il ne prouve pas le comportement face à GitHub. Faire un essai manuel contre un vrai dépôt GitHub privé avant de déployer, ou garder ces trois réglages côté passerelle seulement.
5. **`--require-auth` (C2.4).** Tous les appels de la passerelle à josh doivent porter l'en-tête d'autorisation, y compris l'interface de requêtes. Les bancs core et OIDC le prouvent (ils ont un jeton amont).
6. **`index-pack --strict` (B2.1).** Certains dépôts anciens contiennent des objets que `--strict` refuse. Ici seuls les objets **poussés** sont contrôlés ; garder le message de refus clair (`format : objet Git invalide`).
7. **Second dépôt temporaire (B2.4).** Le rejeu a besoin des objets de la vue (premier dépôt) **et** de H (second). Bien vérifier que le premier ne reçoit jamais H non filtré, même en cas d'erreur.
8. **Sémaphore et `C12`.** Deux pushs simultanés doivent rester possibles (défaut 2).
9. **`env_clear()` (B5.2).** Sans `SSL_CERT_FILE`, `HOME` ou `PATH`, `git` ou le TLS cassent ; le banc OIDC s'appuie sur `SSL_CERT_FILE`.
10. **404 → 401 (B4.1).** Des cas de `tests/e2e/proxy-cases` et des tests unitaires de `proxy.rs` attendent 404 pour un anonyme ; les adapter, sans toucher à L13 (404 **après** authentification).
11. **Invariants de `verify-dist-and-workflows.sh`.** `actions: read` avec `run-id` ; `push: false` ; `include-hidden-files: true` ; chaîne Rust dans `e2e-core` et `e2e-oidc-cli` ; tests de fumée `smoke-dev` et `smoke-clerk`. A4, B1 et § 9 disent quoi y changer ; rien d'autre.
12. **`infra/` n'existe pas.** La porte `trivy config` sur `infra/` est conditionnelle.
13. **Fonctions de `server/crates/*` touchées** (à annoncer aux autres chantiers) : `main` ; `Config::from_env` ; `ProviderConfig::from_env`, `check_claims`, `refresh_keys`, `get_json`, `key_for` ; `handle_with`, `protected_resource`, `ready`, `advertise`, `upload` ; `receive`, `run_push`, `Work::{new, git, run, run_bytes, index_pack, entry, sizes}` ; `JoshSource::{new, git, read_tree, head, run}` ; `check_push`. Aucune signature publique d'`acl` ne change, sauf `compile::check` qui devient `pub`.
14. **Ne pas élargir.** Pas de refonte en modules (ADR-003), pas de multi-tenant, pas de mise à niveau de dépendances hors correctif de faille, dans ces PR.

---

## 12. Décisions et actions réservées à Antoine

| # | Sujet | Ce qu'il faut |
|---|---|---|
| 1 | SEC-01 | Dans les réglages GitHub : créer l'environnement `production` (approbation requise, branche `main` seulement) et y déplacer `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` ; protéger `main` (PR obligatoire, CI obligatoire, exception pour le robot de `cd-dist`) ; vérifier que « exécuter les workflows des PR de forks » est désactivé tant que le lot A n'est pas fusionné. |
| 2 | SEC-02, 08 | Sur Railway, **avant** le lot B1 : définir `OIDC_ORG_ID` (et `ORG_DOMAIN` si un seul domaine), `PUBLIC_URL`, et `OIDC_MAX_LIFETIME_SECS=86400` si les jetons Clerk durent 24 h. Décider si l'on raccourcit la durée côté Clerk. |
| 3 | SEC-02 | Trancher le point 5 de l'ADR-006 : identité = identifiant court, email complet, ou `sub`. Nécessaire avant le multi-tenant. |
| 4 | SEC-07, § 7.5 | Choisir : route interne signée, ou émission des jetons GitHub dans la passerelle. |
| 5 | SEC-09 | Valider le flux de liaison du § 7.1 et le nouveau schéma avant d'écrire le code de l'App GitHub. |
| 6 | SEC-26.6 | Faut-il lier l'auteur des commits à l'identité authentifiée (refus, ou simple ligne `Pushed-By:`) ? |
| 7 | SEC-18 | Faut-il viser une image minimale (ticket), ou rester sur l'image josh avec analyse continue ? |
| 8 | Rotation | Si le dépôt a déjà reçu des PR de forks avec la CI active : considérer `RAILWAY_TOKEN` et le jeton amont comme exposés et les renouveler. |
