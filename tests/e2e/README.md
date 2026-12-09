# Banc de bout en bout : la passerelle Rust devant josh-proxy

Ce banc fait tourner la passerelle d'Étienne (`server/`, binaire `git-acl-gateway`), construite
telle quelle, devant `josh-proxy` durci et un vrai serveur Git amont. Les clients `git` ne
parlent qu'à la passerelle, avec leur seul nom ; **aucun filtre n'est écrit dans les tests** :
c'est la passerelle qui le calcule à partir des fichiers de droits du dépôt.

```bash
tests/e2e/run.sh            # tous les scénarios (environ 4 minutes, + 1 minute de compilation la 1re fois)
tests/e2e/run.sh 04 08      # seulement les scénarios cités
tests/e2e/explorations.sh   # questions ouvertes sur josh (GraphQL, filtres, fraîcheur), sans passerelle
```

Code de sortie : 0 si toutes les propriétés DOIT TENIR tiennent ; 1 sinon ; 3 si
l'environnement ne démarre pas. `STRICT_OBSERVATIONS=1` rend aussi 4 quand une observation
change. Les ÉCARTS à la spécification sont comptés à part et ne font jamais échouer.

Prérequis : `bash`, `git`, `docker compose`, `curl`, `perl` (et `jq` pour `explorations.sh`).
Tout ce que le banc démarre (projet Docker `gitacl-e2e`, dossiers sous `tests/e2e/.work/`)
est détruit à la fin.

## Montage

| Service | Rôle | Joignable depuis le poste |
|---|---|---|
| `upstream` | Serveur Git amont de `tests/phase0` (lighttpd + `git http-backend`), dépôt `private/depot`, compte de service `svc` | non |
| `josh` | `josh-proxy` `r26.08.28` épinglé par empreinte, durci (trois réglages `uploadpack.*SHA1InWant` à faux) | non |
| `passerelle` | Passerelle Rust compilée depuis `server/` (`passerelle.Dockerfile`, image Rust épinglée dans `versions.env`) | oui, `127.0.0.1`, port choisi par Docker |
| `josh-vanilla`, `passerelle-vanilla` | Même passerelle devant josh tel que le lance `server/README.md`, pour le scénario 09 seulement | passerelle seulement |

La passerelle tourne avec ses réglages par défaut (cache des règles 5 s, branche `main`),
sauf `GITACL_REPO=private/depot` et le jeton de service de l'amont.

## Jeu de données

Écrit au format que la passerelle lit réellement (`docs/permissions-spec.md` v2) :
`@all` est le fichier `.org/groups/all.yaml`, chaque fichier porte un marqueur unique.

| Identité | Droits | Vue attendue |
|---|---|---|
| `etienne` | super-admin (`.org/admins.yaml`) | tout, mêmes identifiants que l'amont |
| `alice` | `@all` + `@dev` | tout sauf `rh/direction/` |
| `carole` | `@all` + `@rh` + `@rh-directors` | tout |
| `claire` | `@all` + `@rh` | tout sauf `rh/direction/` |
| `bob` | `@dev` seulement, hors `@all` | `company-brain/` et `dev/` |
| `agent-brain` | nommé dans `company-brain/.permissions` | `company-brain/` |

## Conventions

- **DOIT TENIR** : ce que le plan d'Étienne (`docs/plan-passerelle-fetch.md`, `server/README.md`) promet. Un échec fait échouer le banc.
- **OBSERVATION** : comportement constaté au-delà de ce qu'il promet, consigné avec sa valeur.
- **ÉCART SPEC** : différence avec la spécification du MVP (`openspec/changes/mvp-phase-1/`), consignée telle quelle, jamais corrigée ni masquée.

## Scénarios et résultats (9 décembre 2026)

| N° | Ce qui est vérifié | DOIT TENIR | Obs. | Écarts |
|---|---|---|---|---|
| 01 | Six identités : vue exacte, aucun objet caché, blob caché refusé par identifiant | 17/17 | 2/2 | 3 |
| 02 | Identité absente ou vide → 401 ; inconnue → 403 ; mot de passe ignoré | 5/5 | 2/2 | 4 |
| 03 | Fichier de droits invalide : anciennes règles gardées ; 503 seulement à froid | 4/4 | 2/2 | 1 |
| 04 | Octroi puis restriction : appliqués après le délai du cache ; historique antérieur visible ; clone existant réécrit | 5/5 | 6/6 | 1 |
| 05 | josh et l'amont non publiés ; filtre forgé → 404 ; toutes les branches et étiquettes servies, filtrées | 8/8 | 2/2 | 1 |
| 06 | Fetch sans changement : rien reçu ; coût du premier passage | 6/6 | 1/1 | 0 |
| 07 | `git push` → 403, même super-admin ; amont inchangé | 6/6 | 0/0 | 0 |
| 08 | Commit qui ajoute un secret et restreint le dossier : fuite pendant le cache | 0/0 | 2/2 | 1 |
| 09 | josh non durci : blob et commit cachés servis par identifiant | 0/0 | 3/3 | 1 |
| 10 | Séquence HTTP d'un clone (journaux passerelle et josh) | 3/3 | 2/2 | 0 |

Code de sortie 0. Douze écarts à la spécification, détaillés par chaque scénario.

### Ce qu'il faut retenir

1. **Fuite possible pendant 5 s (08).** Les règles viennent d'un `git fetch` séparé, gardé 5 s en cache ; la vue josh est calculée à la tête du moment, sans épinglage. Un commit qui ajoute un fichier et le restreint dans le même temps est servi avec les anciennes règles pendant ce délai.
2. **Le mot de passe n'est pas lu (02).** L'identité est le nom d'utilisateur ; n'importe qui obtient la vue du super-admin en tapant `etienne`. Le plan le présente comme provisoire.
3. **josh doit être durci (09).** Lancée comme le dit `server/README.md`, la passerelle sert un blob caché à qui connaît son identifiant. Durci (01), le même essai est refusé.
4. **Règles invalides (03).** La passerelle garde les dernières règles valides au lieu de répondre 503 ; une restriction faite dans le même commit qu'une erreur de syntaxe ne s'applique donc pas.
5. **Toutes les branches et étiquettes sont annoncées (05)**, filtrées ; la spécification n'annonce que `main`.
6. **Pas de coupure dans le temps (04)** : après un octroi, tout l'historique du dossier devient visible ; le plan le reconnaît.

### Séquence d'un clone (scénario 10)

1. Client → passerelle : `GET /private/depot.git/info/refs?service=git-upload-pack`.
2. Si le cache des règles a expiré, passerelle → josh : `git fetch` de `…/private/depot.git:[::**/.permissions,::.org/].git` (un `GET …/info/refs`, puis un `POST …/git-upload-pack` seulement si les règles ont changé).
3. Passerelle → josh : `GET /private/depot.git<filtre>.git/info/refs`, filtre calculé pour l'identité (ex. alice : `:/:exclude[::rh/direction/]`).
4. Client → passerelle → josh : `POST /private/depot.git<filtre>.git/git-upload-pack`. josh répond en protocole v0 : une seule négociation.

Chaque requête vers josh déclenche une récupération de l'amont par josh (3 pendant ce clone).

## Explorations (`explorations.sh`)

josh publié sur `127.0.0.1` seulement pour ce script (`compose.explore.yaml`).

| Question | Réponse |
|---|---|
| a. Tête de `main` avec son identifiant d'origine | `git ls-remote` sans filtre, ou GraphQL `{ rev(at:"refs/heads/main") { hash } }` ou `{ refs { name rev { hash } } }` : identifiant de l'amont. |
| b. Filtre qui ne garde que les fichiers de droits | `:[::.org/,::**/.permissions]` (`::**/` prend toutes les profondeurs, racine comprise ; `::*/` un seul niveau). Marche aussi en URL épinglée `@<commit>`. Coût : 22 objets, 2 Ko (petit dépôt) ; 5 objets, 0,4 Ko (dépôt gonflé, règles au seul dernier commit). |
| c. Ce que lit GraphQL (`/~/graphql/<dépôt>`) | Texte d'un fichier à une révision, avec ou sans filtre ; liste des fichiers ; historique avec identifiants d'origine (`rev(original:true)`, `limit` obligatoire, sinon une seule entrée) ; fichiers modifiés (un renommage = suppression + ajout du même blob). `rev(at:"<commit>")` échoue sur un commit que josh n'a pas encore vu ; `at:"refs/heads/main"` marche. |
| d. Fraîcheur | Chaque requête GraphQL et chaque `info/refs` déclenche une récupération de l'amont (aucun intervalle minimum) ; aucune récupération sans requête. Un commit poussé dans l'amont est vu à la requête suivante. |
| e. Historique des droits avec identifiants d'origine | Une seule requête GraphQL : `rev(at:"refs/heads/main") { rev(filter:":[::.org/,::**/.permissions]") { history(limit:N) { rev(original:true){hash parents{hash}} files{path text} } } }`. Identifiants identiques à `git log -- .org .permissions '*.permissions'` dans l'amont. |
| f. Coût du premier passage | GraphQL : 64 ms à froid, 28 ms ensuite (petit) ; 420 ms puis 30 ms (gonflé). Clone de la vue des droits : 0,11 à 0,18 s. Fetch sans changement : 0,05 s. Passerelle (06) : `ls-remote` 35 ms en cache, 65 ms quand les règles sont relues. |

## Fichiers

| Fichier | Rôle |
|---|---|
| `compose.yaml`, `compose.explore.yaml` | Services du banc ; surcharge qui publie josh pour les explorations |
| `passerelle.Dockerfile`, `versions.env` | Construction de la passerelle depuis `server/` avec une image Rust épinglée |
| `lib/e2e.sh` | Démarrage, jeu de données, écriture dans l'amont, journaux, `ecart` ; réutilise `tests/phase0/lib/common.sh` |
| `scenarios/NN-*.sh` | Un scénario par fichier, lançable seul |
| `run.sh` | Lance les scénarios et affiche le tableau des résultats |
