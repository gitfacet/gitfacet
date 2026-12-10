# Banc de bout en bout : la passerelle Rust devant josh-proxy

Ce banc fait tourner la passerelle de `server/` (binaire `git-acl-gateway`), construite
telle quelle, devant `josh-proxy` durci et un vrai serveur Git amont. Les clients `git` ne
parlent qu'à la passerelle, avec leur seul nom ; **aucun filtre n'est écrit dans les tests** :
c'est la passerelle qui le calcule à partir des fichiers de droits du dépôt.

```bash
tests/e2e/run.sh            # tous les scénarios (environ 5 minutes, + 1 à 2 minutes de compilation la 1re fois)
tests/e2e/run.sh 04 08      # seulement les scénarios cités
tests/e2e/explorations.sh   # questions ouvertes sur josh (GraphQL, filtres, fraîcheur), sans passerelle
tests/e2e/run-core.sh       # les 82 scénarios de SCENARIOS.md (module core), environ 4 minutes
tests/e2e/run-core.sh L05 X04   # seulement les scénarios cités
```

**Banc `core` (`run-core.sh`, `core/`)** : chaque scénario de [`SCENARIOS.md`](SCENARIOS.md)
part du jeu de référence (§2, variante « sans `@all` » pour L03, L08, A05) rechargé dans un amont
Git local, et vérifie deux choses : ce que voit le client `git` (sortie, code de retour, fichiers,
historique) et l'état de l'amont (tête, arbres, branches, historique linéaire). Passerelles
lancées sur le poste en `IDENTITY_PROVIDER=dev` (une principale, une à 1 Mio par fichier pour
X12, une derrière un relais qui modifie l'amont juste avant l'écriture pour X15) ; josh et
l'amont dans le projet Docker `gitacl-core`, arrêté à la fin sauf avec `KEEP=1`. Entre deux
scénarios, les paquets internes de josh sont regroupés (josh r26.08.28 ne lit plus son dépôt
au-delà de 32 paquets). Journaux : `tests/e2e/.work/core/gateway-*.log`.

Code de sortie : 0 si toutes les propriétés DOIT TENIR tiennent ; 1 sinon ; 3 si
l'environnement ne démarre pas. `STRICT_OBSERVATIONS=1` rend aussi 4 quand une observation
change. Les ÉCARTS à la spécification sont comptés à part et ne font jamais échouer.

Prérequis : `bash`, `git`, `docker compose`, `curl`, `perl`, `python3` (relais du scénario 12)
et `jq` pour `explorations.sh`.
Tout ce que le banc démarre (projet Docker `gitacl-e2e`, dossiers sous `tests/e2e/.work/`)
est détruit à la fin. `GITACL_E2E_PROJECT=<nom>` change le nom du projet Docker et des images
construites (amont, passerelle) : deux bancs peuvent tourner en même temps sur la même machine.

> **Identité (9 décembre 2026)** : les passerelles du banc tournent en `IDENTITY_PROVIDER=oidc`
> devant un fournisseur d'identité simulé (service `idp`, https, clés RSA tirées au démarrage) ;
> chaque identité est présentée comme un jeton signé en mot de passe (`token_for`, `gw_url`,
> `basic_as` dans `lib/e2e.sh`, seul endroit à changer). Scénario 02 : 37/37 tenus sur le code
> d'Étienne (`263aeea`), 4 cas de panne du fournisseur consignés en écarts (401 au lieu de 503,
> `/ready` 200 pendant la panne). **Scénario 13 en cours** : il échoue depuis le passage en
> `oidc` (clones refusés), retiré de la liste par défaut ; `run.sh 13` le lance encore.
> `GITACL_E2E_PROJECT=<nom>` change le nom du projet Docker pour faire tourner deux bancs.
> Le mode harnais (`run.sh up|proxy-test…`, `proxy-cases/`) reste en `IDENTITY_PROVIDER=dev`.

## Montage

| Service | Rôle | Joignable depuis le poste |
|---|---|---|
| `upstream` | Serveur Git amont de `tests/phase0` (lighttpd + `git http-backend`), dépôt `private/depot`, compte de service `svc` | non |
| `josh` | `josh-proxy` `r26.08.28` épinglé par empreinte, durci (trois réglages `uploadpack.*SHA1InWant` à faux) | non |
| `passerelle` | Passerelle Rust compilée depuis `server/` (`passerelle.Dockerfile`, image Rust épinglée dans `versions.env`) | oui, `127.0.0.1`, port choisi par Docker |
| `josh-vanilla`, `passerelle-vanilla` | Même passerelle devant josh tel que livré, sans les trois réglages, pour le scénario 09 seulement : la passerelle refuse d'y démarrer | passerelle seulement (tant qu'elle tourne) |

La passerelle tourne avec ses réglages par défaut (branche `main`), sauf
`GITACL_REPO=private/depot` et le jeton de service de l'amont.

## Jeu de données

Écrit au format que la passerelle lit réellement (`docs/permissions-spec.md` v2) :
`@all` est le fichier `.org/groups/all.yaml`, chaque fichier porte un marqueur unique.

| Identité | Droits | Vue attendue |
|---|---|---|
| `etienne` | super-admin (`admin: true` in `.org/users.yaml`) | tout, mêmes identifiants que l'amont |
| `alice` | `@all` + `@dev` | tout sauf `rh/direction/` |
| `carole` | `@all` + `@rh` + `@rh-directors` | tout |
| `claire` | `@all` + `@rh` | tout sauf `rh/direction/` |
| `bob` | `@dev` seulement, hors `@all` | `company-brain/` et `dev/` |
| `agent-brain` | nommé dans `company-brain/.permissions` | `company-brain/` |

## Conventions

- **DOIT TENIR** : ce que le plan d'Étienne (`docs/plan-passerelle-fetch.md`, `server/README.md`) promet. Un échec fait échouer le banc.
- **OBSERVATION** : comportement constaté au-delà de ce qu'il promet, consigné avec sa valeur.
- **ÉCART SPEC** : différence avec la spécification du MVP (`openspec/changes/mvp-phase-1/`), consignée telle quelle, jamais corrigée ni masquée.

## Scénarios et résultats (9 décembre 2026, après les corrections de `server/`)

| N° | Ce qui est vérifié | DOIT TENIR | Obs. | Écarts |
|---|---|---|---|---|
| 01 | Six identités : vue exacte, aucun objet caché, blob caché refusé par identifiant | 17/17 | 2/2 | 3 |
| 02 | Identité absente ou vide → 401 ; inconnue → 403 ; mot de passe ignoré | 5/5 | 2/2 | 4 |
| 03 | Fichier de droits invalide à la tête : 503 pour tous, `/ready` 503, motif journalisé ; reprise seule après correction | 13/13 | 0/0 | 0 |
| 04 | Octroi puis restriction : appliqués dès la requête suivante ; rien d'antérieur à l'octroi ; clone existant mis à jour par avance rapide après l'octroi | 10/10 | 0/0 | 0 |
| 05 | josh et l'amont non publiés ; filtre ou commit forgé → 404 ; seules `HEAD` (→ `main`) et `main` annoncées, en v2 et v0 ; ni branche ni étiquette servie, même au super-admin | 19/19 | 0/0 | 0 |
| 06 | Fetch sans changement : rien reçu ; coût du premier passage | 6/6 | 1/1 | 0 |
| 07 | `git push` : accepté là où l'identité écrit (super-admin partout), refusé ailleurs et hors de `main` sans fuite ; amont linéaire | 15/15 | 0/0 | 0 |
| 08 | Commit qui ajoute un secret et ferme son dossier : jamais servi avec les anciennes règles, même en clonant aussitôt (6 clones v2/v0, 1 fetch) | 7/7 | 0/0 | 0 |
| 09 | Mode d'emploi de `server/` : josh durci partout ; passerelle devant josh non durci : refuse de démarrer | 8/8 | 1/1 | 0 |
| 10 | Séquence HTTP d'un clone : toutes les requêtes vers josh épinglées sur la même tête ; interface de requêtes appelée deux fois (tête, historique des droits) | 5/5 | 1/1 | 0 |
| 11 | Protocoles v2 et v0 : `ls-remote`, `clone`, `clone --depth 1`, `fetch`, `fetch --depth 1`, `pull`, demande compressée (gzip) | 20/20 | 0/0 | 0 |
| 12 | `main` avance entre l'annonce et la demande d'objets d'un clone (v2, v0) ou d'un fetch : réussite avec la vue annoncée, rien au-delà de ses droits | 15/15 | 0/0 | 0 |
| 13 | Dépôt réel `etdej/git-acl-demo` (`a98ef33`) : vues des 6 rôles (`etienne`, `alice`, `bob`, `claire`, `carole`, `julien`), rejets auth (401/403), 4 pushs refusés sans fuite et amont inchangé | 85/85 | 0/0 | 0 |
| 20 | Coupure dans le temps : quatre octrois et deux restrictions, cinq clones vérifiés commit par commit (noms, contenus, messages) contre un oracle écrit à la main ; vues des autres inchangées ; fetch ordinaire après un octroi ; durées | 29/29 | 0/0 | 0 |

Code de sortie 0. Sept écarts à la spécification restent consignés (01, 02) : identité,
`@all`, `.org/`, agents, majuscules, barre finale des exclusions.

Avant la coupure dans le temps (même date, passerelle du commit `6c9d3cb`) : 04 montrait
l'historique antérieur à l'octroi (écart consigné) ; 20 échoue (21/29) : 32 chemins illisibles
montrés à claire et bob, fetch de claire forcé après un octroi.

Avant les corrections (même date, passerelle du commit `574646b`) : 03 gardait les anciennes
règles (4/4 tenues, mais l'écart était consigné) ; 05 annonçait toutes les branches et
étiquettes ; 08 servait le secret pendant les 5 s du cache ; 09 servait un blob caché devant
josh non durci ; 11 et 12 n'existaient pas. Douze écarts consignés au lieu de huit.

### Ce qu'il faut retenir

1. **Un commit par requête (08, 10, 12).** La passerelle lit la tête H une fois par requête (interface de requêtes de josh), les règles de H par l'adresse épinglée `…@H:[::**/.permissions,::.org/].git`, et relaie vers `…@H<filtre>.git`. Un commit qui ajoute un fichier et ferme son dossier n'est jamais servi avec les règles d'avant, même en clonant aussitôt.
2. **Une seule branche (05, 11).** La passerelle réécrit l'annonce de josh (`HEAD`, `refs/heads/_<H>`) en `HEAD` → `refs/heads/main` et `refs/heads/main` ; elle parle v0 à josh et au client, un client v2 se replie sur v0.
3. **`main` qui bouge pendant un clone (12).** La demande d'objets est servie au commit annoncé à cette identité, avec ses règles : le clone réussit avec la vue annoncée ; le fetch suivant reçoit la nouvelle.
4. **Règles invalides (03)** : 503 pour tous et `/ready` 503 jusqu'au commit qui les corrige ; plus de repli sur les règles d'avant.
5. **josh durci (09)** : le mode d'emploi et le test de `server/` le durcissent ; la passerelle refuse de démarrer devant un josh qui annonce `allow-tip-sha1-in-want` ou `allow-reachable-sha1-in-want`.
6. **Coupure dans le temps (04, 20).** Aucun commit d'une vue ne montre un chemin que la personne ne pouvait pas lire à ce commit, ou ne peut pas lire à la tête. La passerelle lit l'historique des droits à H par l'interface de requêtes de josh (identifiants d'origine des seuls commits qui changent les droits) et compose un filtre par périodes, par exemple pour claire (20) : `:~(history="no-splice")[:rev(<G3:exclude[::dev/,::rh/direction/],<G4:exclude[::dev/],_:nop)]`. Une personne sans changement de droits garde le filtre simple d'aujourd'hui : mêmes identifiants de commit, ses clones avancent par un fetch ordinaire. Un octroi n'ajoute qu'un commit à la vue de la personne (fetch en avance rapide, 6 objets dans 20).
7. **Restent ouverts** : le mot de passe n'est pas lu (02) ; les écarts de format (01, 02) ; les fichiers déplacés hors d'un dossier protégé (D28, D29) ; le message d'un commit qui touche à la fois un chemin visible et un chemin caché reste visible.

### Séquence d'un clone (scénario 10)

1. Client → passerelle : `GET /private/depot.git/info/refs?service=git-upload-pack`.
2. Passerelle → josh : `POST /~/graphql/private/depot.git` (`{ rev(at:"refs/heads/main") { hash } }`) : tête H.
3. Si les règles de H ne sont pas en mémoire, passerelle → josh : `git fetch` de `…/private/depot.git@H:[::**/.permissions,::.org/].git` (`GET …/info/refs`, puis `POST …/git-upload-pack`).
3 bis. Si l'historique des droits de H n'est pas en mémoire, passerelle → josh : `POST /~/graphql/private/depot.git` (`rev(at:H){rev(filter:<droits>){history(limit:5001){hash rev(original:true){hash parents{hash}}}}}`) ; les états anciens sont lus dans la récupération de l'étape 3. Si la personne a des bornes, la passerelle vérifie aussi par cette interface que `main` n'a aucune fusion après la plus ancienne (parcours du premier parent, gardé d'une tête à l'autre).
4. Passerelle → josh : `GET /private/depot.git@H<filtre>.git/info/refs` ; l'annonce est réécrite (`HEAD` → `main`).
5. Client → passerelle → josh : `POST /private/depot.git@H<filtre>.git/git-upload-pack`, au H annoncé à cette identité (sans relire la tête).

Coût mesuré (06, petit dépôt) : `git ls-remote` 46 ms en médiane quand les règles de la tête sont en mémoire, 81 ms quand la tête vient de changer (règles et historique des droits relus). Avant : 44 ms et 68 ms (et, plus tôt encore, 28 à 35 ms et 37 à 65 ms).

Coût de la coupure dans le temps (20, dépôt de 16 commits, médianes en ms, avant = passerelle de `6c9d3cb` sur la même machine) :

| Identité | Périodes | `ls-remote` premier après démarrage | `ls-remote` ensuite | `clone` |
|---|---|---|---|---|
| alice | aucune | 113 (avant 52) | 47 (avant 48) | 156 (avant 137) |
| bob | deux | 56 (avant 56) | 47 (avant 48) | 144 (avant 147) |
| claire | trois | 58 (avant 59) | 45 (avant 53) | 146 (avant 162) |

Le premier appel après démarrage paie la lecture de l'historique des droits (une fois par tête, pour toutes les identités) ; ensuite l'écart reste dans le bruit de mesure.

## Explorations (`explorations.sh`)

josh publié sur `127.0.0.1` seulement pour ce script (`compose.explore.yaml`).

| Question | Réponse |
|---|---|
| a. Tête de `main` avec son identifiant d'origine | `git ls-remote` sans filtre, ou GraphQL `{ rev(at:"refs/heads/main") { hash } }` ou `{ refs { name rev { hash } } }` : identifiant de l'amont. |
| b. Filtre qui ne garde que les fichiers de droits | `:[::.org/,::**/.permissions]` (`::**/` prend toutes les profondeurs, racine comprise ; `::*/` un seul niveau). Marche aussi en URL épinglée `@<commit>`. Coût : 22 objets, 2 Ko (petit dépôt) ; 5 objets, 0,4 Ko (dépôt gonflé, règles au seul dernier commit). |
| c. Ce que lit GraphQL (`/~/graphql/<dépôt>`) | Texte d'un fichier à une révision, avec ou sans filtre ; liste des fichiers ; historique avec identifiants d'origine (`rev(original:true)`, `limit` obligatoire, sinon une seule entrée) ; fichiers modifiés (un renommage = suppression + ajout du même blob). `rev(at:"<commit>")` échoue sur un commit que josh n'a pas encore vu ; `at:"refs/heads/main"` marche. |
| d. Fraîcheur | Chaque requête GraphQL et chaque `info/refs` déclenche une récupération de l'amont (aucun intervalle minimum) ; aucune récupération sans requête. Un commit poussé dans l'amont est vu à la requête suivante. |
| e. Historique des droits avec identifiants d'origine | Une seule requête GraphQL : `rev(at:"refs/heads/main") { rev(filter:":[::.org/,::**/.permissions]") { history(limit:N) { rev(original:true){hash parents{hash}} files{path text} } } }`. Identifiants identiques à `git log -- .org .permissions '*.permissions'` dans l'amont. |
| f. Coût du premier passage | GraphQL : 64 ms à froid, 28 ms ensuite (petit) ; 420 ms puis 30 ms (gonflé). Clone de la vue des droits : 0,11 à 0,18 s. Fetch sans changement : 0,05 s. Passerelle (06) : voir « Séquence d'un clone ». |

## Mode harnais proxy local (`up`, `proxy-test`, `self-test`)

En plus des 13 scénarios Docker ci-dessus, `tests/e2e/run.sh` expose des sous-commandes pour tester un binaire proxy local (celui de `server/` via `--gateway`, ou tout autre binaire via `--proxy-cmd` / `--proxy-url`) contre le dépôt `etdej/git-acl-demo` chargé dans le même conteneur `upstream` + `josh` durci (ports publiés sur `127.0.0.1` uniquement via `compose.dev.yaml`) :

```bash
tests/e2e/run.sh up                                  # démarre upstream (etdej/git-acl-demo) + josh et affiche les env vars
tests/e2e/run.sh proxy-test --gateway 01 02 04       # compile/lance server/ et évalue réponse client + état final amont
tests/e2e/run.sh proxy-test --proxy-cmd '<cmd>'      # branche un binaire proxy en cours de dev (IDENTITY_PROVIDER=dev)
tests/e2e/run.sh inspect                             # HEAD, branches, historique et arborescence de l'amont
tests/e2e/run.sh reset                               # réinitialise l'amont au commit a98ef33 depuis .cache/
tests/e2e/run.sh self-test                           # valide le harnais de bout en bout via passthrough_stub.py
tests/e2e/run.sh down [--purge-cache]                # arrête les conteneurs et nettoie .work/
```

Les 5 cas de `proxy-cases/` (`01` visibilité Alice, `02` rôles & 401, `03` écriture autorisée, `04` écriture refusée/collision/branche, `05` concurrence parallèle + rebase) évaluent systématiquement la **réponse renvoyée au client** et l'**état final du dépôt amont**. Sur la passerelle actuelle de `server/` (lecture seule), `01`, `02` et `04` passent ; `03` et `05` servent de cible dès que le push sera implémenté.

## Fichiers

| Fichier | Rôle |
|---|---|
| `compose.yaml`, `compose.explore.yaml`, `compose.dev.yaml` | Services du banc ; surcharges optionnelles pour `explorations.sh` et le mode harnais proxy local |
| `passerelle.Dockerfile`, `versions.env` | Construction de la passerelle depuis `server/` avec une image Rust épinglée |
| `lib/e2e.sh` | Démarrage, jeu de données, bundle `etdej/git-acl-demo`, écriture dans l'amont, journaux, `ecart`, relais du scénario 12 ; réutilise `tests/phase0/lib/common.sh` |
| `lib/proxy_cli.sh`, `lib/proxy_harness.sh`, `lib/passthrough_stub.py` | Sous-commandes du harnais proxy local (`up`, `proxy-test`, `self-test`, `inspect`, `reset`, `down`) et assertions client + amont |
| `lib/pause-proxy.py` | Relais HTTP local qui retient la première demande d'objets d'un clone le temps d'écrire un commit dans l'amont (scénario 12) |
| `scenarios/NN-*.sh` | Scénarios `01` à `13` du banc standard Docker, lançables seuls |
| `proxy-cases/NN-*.sh` | Cas `01` à `05` du mode harnais proxy local (visibilité, écriture, concurrence) |
| `run.sh` | Point d'entrée unique : scénarios `01`..`13` ou sous-commandes harnais proxy |
