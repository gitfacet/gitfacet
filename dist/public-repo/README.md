# Export open source vers `gitfacet/gitfacet-server`

Ce dossier contient ce qui ne vit que dans le dépôt public : ses workflows, ses règles de
relecture, sa licence, son README. Le reste du dépôt public (serveur, CLI `gfct`, image Docker)
est copié depuis ce dépôt-ci par `dist/assemble-public.sh`.

Ce fichier-ci est une notice interne : il n'est pas exporté. Le README du dépôt public est
`README.public.md`.

## 1. Vue d'ensemble

1. Une fusion sur `main` ici déclenche la chaîne de livraison habituelle (`cd-dist`, puis
   `cd-e2e-live`).
2. Après sa réussite, `cd-public-pr` assemble l'export, le contrôle en entier, puis pousse la
   branche `sync/oss-main` sur le dépôt public et y ouvre (ou met à jour) une pull request.
3. **Un humain relit et fusionne** cette pull request sur `main` du dépôt public. Aucun
   automate ne peut le faire à sa place.
4. La fusion déclenche `publish.yml` côté public : contrôles, construction de l'image pour
   processeurs Intel/AMD et ARM, publication sur GHCR (`ghcr.io/gitfacet/gitfacet-server`) et
   Docker Hub, preuve de provenance signée, puis re-téléchargement anonyme de l'image pour
   vérifier qu'elle est publique et qu'elle démarre.
5. Ici, `cd-public-verify` vérifie chaque jour que le dépôt public et l'image publiée
   correspondent toujours au code libre de `main`.

Une pull request n'est ouverte que si le code libre a changé. Un commit qui ne touche que le
site, l'infrastructure ou la documentation interne n'en ouvre pas.

## 2. Ce qui est exporté, ce qui ne l'est jamais

**Exporté** (liste blanche, fichiers suivis par git seulement) :

- `server/crates/{acl,core,gateway}` et les six modules libres : `identity-dev`,
  `identity-oidc`, `tenant-single`, `upstream-github`, `upstream-local-git`, `policy-josh` ;
- `cli/` et les deux scripts dont ses tests ont besoin ;
- le packaging : `Dockerfile`, `entrypoint.sh`, `docker-compose.yml`, `railway.toml`,
  `git-acl.example.env`, `versions.env`, `.dockerignore` ;
- `LICENSE` (MIT), `README.md`, `SECURITY.md`, `deny.toml`, `.trivyignore`,
  `PUBLIC_MANIFEST.json`.

**Jamais exporté** : `server/modules/tenant-saas`, `server/modules/josh-pool`,
`server/crates/saas`, `dist/Dockerfile.saas`, `dist/saas`, `web/`, `infra/`, `docs/security/`,
`docs/design/`, `openspec/`, `dist/release/`.

`server/Cargo.toml` et `server/Cargo.lock` sont réécrits pour ne plus citer les trois paquets
privés. `tests/ci/verify-public-export.sh` refuse l'export s'il y reste un chemin, un nom de
paquet, un symbole, un nom de secret ou un jeton privé.

`PUBLIC_MANIFEST.json` porte `oss_tree_sha256`, l'empreinte de tout l'arbre exporté (contenu
et bit exécutable de chaque fichier, hors `.github/`). C'est elle qui dit si le code libre a
changé. Le dépôt public la recalcule à chaque exécution : une pull request qui modifierait le
code sans passer par la synchronisation échoue au contrôle « manifeste ».

## 3. Fichiers

| Fichier | Rôle |
| --- | --- |
| `dist/assemble-public.sh [--with-governance] [DOSSIER]` | Assemble l'export. `--with-governance` ajoute `.github/` (premier commit du dépôt public seulement). |
| `dist/public-repo/.github/workflows/ci.yml` | CI du dépôt public : tourne sur du code non relu, ne détient rien. |
| `dist/public-repo/.github/workflows/publish.yml` | Publication de l'image : ne tourne que sur `main` et les étiquettes `vX.Y.Z` du dépôt public. |
| `dist/public-repo/.github/{CODEOWNERS,dependabot.yml}` | Relecteurs obligatoires ; mises à jour automatiques des actions GitHub. |
| `tests/ci/verify-public-export.sh DOSSIER` | Porte de sortie : audit des deux workflows publics, contenu privé, Rust, image, scans. |
| `tests/ci/verify-public-sync.sh` | État de la synchronisation (section 7). |
| `tests/ci/test-public-sync.sh` | Tests du précédent contre de faux serveurs locaux. |
| `.github/workflows/cd-public-pr.yml` | Ouvre ou met à jour la pull request de synchronisation. |
| `.github/workflows/cd-public-verify.yml` | Contrôle quotidien. |
| `.github/workflows/ci.yml`, job `public-export` | Rejoue l'assemblage et tous les contrôles à chaque pull request ici. |

## 4. Menaces et parades

Une « pwn request » est une pull request venue d'un inconnu qui parvient à faire exécuter son
code par un workflow détenant des secrets ou des droits d'écriture. Une attaque latérale part
d'un élément compromis (une action, un jeton, une copie du dépôt) pour atteindre la publication.

| Menace | Parade |
| --- | --- |
| Une pull request d'un inconnu exécute son code avec des secrets | Le dépôt public n'utilise ni `pull_request_target` ni `workflow_run` (les deux déclencheurs qui donnent des secrets à du code non relu). `ci.yml` n'a que `pull_request` et `push`, aucun secret, aucun environnement, des droits réduits à la lecture du code. |
| Une pull request modifie un workflow pour voler un secret | Le seul secret (`DOCKERHUB_TOKEN`) est rangé dans l'environnement protégé `release`, que GitHub ne délivre qu'aux exécutions sur `main` et `v*`. `publish.yml` ne se déclenche jamais sur une pull request. |
| Publication depuis une copie du dépôt ou une autre branche | Chaque job de `publish.yml` exige le dépôt `gitfacet/gitfacet-server` et `main` ou une étiquette `v*`. Le commit d'une étiquette doit déjà appartenir à `main`. |
| Le jeton de synchronisation est volé | Il ne peut ni modifier un workflow (pas de permission « Workflows » : GitHub refuse le push), ni écrire sur `main` (branche protégée), ni approuver sa propre pull request. Il ne donne accès qu'au dépôt public. |
| La synchronisation glisse une modification de `.github/` | L'export ne contient pas `.github/` ; `cd-public-pr` refuse de pousser si la différence touche `.github/`, puis revérifie la liste des fichiers de la pull request ; `CODEOWNERS` impose la relecture d'un mainteneur. |
| Du code privé fuit dans l'export | Liste blanche à l'assemblage, puis `verify-public-export.sh` avant tout contact avec le jeton. Ce contrôle tourne aussi sur chaque pull request ici. |
| Le code du dépôt privé exécuté pendant la synchronisation vole le jeton | Le job qui détient `PUBLIC_SYNC_TOKEN` ne récupère pas ce dépôt et n'exécute aucun de ses scripts : il reçoit une archive, en vérifie l'empreinte, et pousse. |
| Une action GitHub tierce est compromise | Toutes les actions sont épinglées par empreinte de commit (40 caractères). Le jeton de `checkout` n'est jamais conservé. Le job de publication n'utilise aucun cache. |
| Un cache empoisonné par une pull request contamine l'image | `publish.yml` construit sans cache (`no-cache`). |
| Du code est modifié sur le dépôt public sans passer par ici | Le contrôle « manifeste » échoue ; `main` protégée ; le contrôle quotidien signale l'écart (`DRIFT`). |
| L'image publiée ne vient pas du code relu | Libellé `org.opencontainers.image.revision` comparé au dernier commit de `main` ; preuve de provenance signée, vérifiable par `gh attestation verify` ; contrôle quotidien (`IMAGE_STALE`). |
| L'image est publiée mais reste privée | `verify-published` la télécharge sans s'identifier ; un échec fait échouer la publication. |

## 5. Amorçage, une seule fois

À faire par un propriétaire de l'organisation `gitfacet`, dans cet ordre.

1. **Créer le dépôt** `gitfacet/gitfacet-server`, public, vide (sans README ni licence).
2. **Créer l'équipe** `@gitfacet/maintainers` et lui donner le droit d'écriture sur le dépôt
   (`CODEOWNERS` la désigne comme relectrice obligatoire).
3. **Premier commit**, depuis une copie à jour de `main` de ce dépôt :
   ```sh
   dist/assemble-public.sh --with-governance /tmp/gitfacet-server
   bash tests/ci/verify-public-export.sh /tmp/gitfacet-server
   cd /tmp/gitfacet-server && git init -b main && git add -A
   git commit -m "Premier export" && git remote add origin git@github.com:gitfacet/gitfacet-server.git
   git push -u origin main
   ```
   C'est le seul moment où `.github/` est poussé par cette voie. Ensuite, toute évolution des
   workflows publics se fait par une pull request manuelle sur le dépôt public, à partir de
   `dist/public-repo/.github/`.
4. **Environnement `release`** (Settings → Environments) : branches et étiquettes autorisées
   limitées à `main` et `v*` ; relecteurs obligatoires si l'on veut un second accord avant
   chaque publication ; interdire aux administrateurs de passer outre.
5. **Secrets et variables de l'environnement `release`** (pas du dépôt) : section 6.
6. **Protection de `main`** (Settings → Rules) :
   - pull request obligatoire, une approbation au moins, relecture des « Code Owners »
     obligatoire, approbation annulée à chaque nouveau commit ;
   - contrôles obligatoires : les six jobs de `ci.yml` (`manifest`, `server`, `cli`,
     `security-rust`, `security-config`, `docker-build-and-scan`) ;
   - pas de push direct, pas de push forcé, pas de suppression, aucune exception, y compris
     pour les administrateurs.
7. **Protection des étiquettes `v*`** : création réservée aux mainteneurs, ni modification ni
   suppression.
8. **Réglages Actions** (Settings → Actions → General) : droits du jeton par défaut en lecture
   seule ; approbation obligatoire avant d'exécuter les workflows de tout contributeur
   extérieur ; interdire à Actions de créer ou d'approuver des pull requests.
9. **Première publication** : relancer `publish` à la main sur `main` (ou fusionner une première
   pull request). Puis, une seule fois, rendre le paquet GHCR public (page du paquet → Package
   settings → Change visibility) et le rattacher au dépôt. Tant que ce n'est pas fait, le job
   `verify-published` échoue : c'est voulu.
10. **Côté privé** : créer `PUBLIC_SYNC_TOKEN` (section 6), puis lancer `cd-public-verify` à la
    main avec « Échouer si le dépôt public n'existe pas encore » coché.

## 6. Secrets et variables

Aucun secret n'est écrit dans le code. Tout se règle dans GitHub.

**Dépôt public, environnement `release` uniquement**

| Nom | Type | Contenu |
| --- | --- | --- |
| `DOCKERHUB_TOKEN` | secret | Jeton d'accès Docker Hub limité à l'écriture sur le dépôt d'images. |
| `DOCKERHUB_USERNAME` | variable | Compte Docker Hub propriétaire du jeton. |
| `DOCKERHUB_REPO` | variable | Dépôt d'images, sous la forme `compte/gitfacet-server`. |

Si l'un des trois manque, seule la publication GHCR a lieu. GHCR n'a besoin d'aucun secret :
le jeton temporaire de l'exécution suffit.

**Dépôt privé**

| Nom | Type | Contenu |
| --- | --- | --- |
| `PUBLIC_SYNC_TOKEN` | secret de l'environnement `public-sync` | Jeton à permissions fines, limité au dépôt `gitfacet/gitfacet-server` : « Contents » en écriture, « Pull requests » en écriture, **pas** « Workflows », rien d'autre. |
| `PUBLIC_DOCKERHUB_REPO` | variable (facultative) | Même valeur que `DOCKERHUB_REPO` : active le contrôle quotidien de Docker Hub. |

À propos de `PUBLIC_SYNC_TOKEN` :

- il doit appartenir à un compte de service (ou à une application GitHub) distinct des
  mainteneurs : l'auteur d'une pull request ne peut pas l'approuver lui-même, ce qui garantit
  la relecture humaine ;
- l'environnement `public-sync` de ce dépôt doit être limité à la branche `main` ;
- lui donner une date d'expiration et le renouveler ;
- sans lui, `cd-public-pr` annonce qu'il ne synchronise pas et réussit.

## 7. États du contrôle de synchronisation

`tests/ci/verify-public-sync.sh` termine par une ligne `PUBLIC_SYNC_STATUS=<état>`.

| État | Sens | Résultat |
| --- | --- | --- |
| `IN_SYNC` | `main` public et l'image publiée correspondent au code libre courant. | succès |
| `PR_OPEN` | Une pull request de synchronisation à jour attend sa fusion. | échec ; succès avec `--allow-pending-pr` |
| `DRIFT` | `main` public diffère du code libre, sans pull request à jour. | échec |
| `IMAGE_STALE` | `main` public est à jour, mais l'image ne vient pas de son dernier commit, ou n'est pas publique. | échec |
| `NOT_BOOTSTRAPPED` | Le dépôt public n'existe pas encore, ou n'est pas public. | succès ; échec avec `--require-bootstrapped` |

`cd-public-pr` tolère `PR_OPEN` (c'est l'état normal juste après l'ouverture de la pull
request). `cd-public-verify`, quotidien, est strict : une pull request qui attend depuis la
veille le fait échouer, ce qui sert de rappel.

`IMAGE_STALE` apparaît aussi pendant qu'une publication est en cours (une à deux heures après
une fusion, la construction ARM étant émulée). Relancer le contrôle une fois la publication
terminée.

## 8. Commandes locales

```sh
dist/assemble-public.sh /tmp/export              # assembler
bash tests/ci/verify-public-export.sh /tmp/export  # tout contrôler (cargo et docker requis)
bash tests/ci/test-public-sync.sh                # tests du contrôle de synchronisation
bash tests/ci/verify-public-sync.sh              # état réel, en lecture seule
```

## 9. Limites connues

- **Contributions externes.** Une pull request ouverte sur le dépôt public et qui modifie le
  code échoue au contrôle « manifeste ». Le changement doit être reporté ici, puis il revient
  par la synchronisation. Seules les modifications de `.github/` se fusionnent directement.
- **Workflows publics.** Ils ne sont pas synchronisés automatiquement (le jeton n'en a pas le
  droit). Une modification de `dist/public-repo/.github/` doit être reportée à la main sur le
  dépôt public ; les mises à jour d'actions faites là-bas par Dependabot doivent être reportées
  ici.
- **`Cargo.lock`.** Il est filtré sans appeler `cargo`. Si le filtrage devenait faux,
  `cargo --locked` échouerait dans `verify-public-export.sh`, avant toute publication.
