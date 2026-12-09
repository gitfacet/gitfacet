# Banc de test phase 0 — hypothèses josh

Vérifie, sur un vrai `josh-proxy`, les hypothèses dont dépend git-acl : vue filtrée,
push à travers une vue, coupure dans le temps (`birth_commit`), révocation, stabilité
des identifiants, jeton de service, objets cachés demandés par identifiant.

## Prérequis

- `bash` (3.2 suffit), `git`, `docker` avec `docker compose`.
- Aucun port fixe : Docker choisit des ports libres, liés à `127.0.0.1`.
- Tout tourne dans le projet compose `gitacl-phase0`, détruit à la fin (conteneurs,
  volumes, réseau). Les dépôts de test sont créés dans un dossier temporaire.

## Lancer

```bash
tests/phase0/run.sh            # tous les scénarios, tableau final, code de sortie
tests/phase0/run.sh 06 07      # seulement les scénarios 06 et 07
tests/phase0/scenarios/06-octroi-coupure-temps.sh   # un scénario seul (démarre et détruit son environnement)
```

Code de sortie : `0` si toutes les propriétés DOIT TENIR tiennent, `1` sinon, `3` si
l'environnement ne démarre pas. Avec `STRICT_OBSERVATIONS=1`, un écart d'observation
donne `4`.

## DOIT TENIR et OBSERVATION

- **DOIT TENIR** : propriété sans laquelle le produit n'existe pas (aucune fuite de
  contenu, push au bon endroit, avance rapide après octroi…). Un échec rend le code
  de sortie non nul.
- **OBSERVATION** : comportement de josh consigné tel qu'il a été constaté (ex. : un
  push hors vue est ignoré en silence). Chaque observation compare le constat à la
  valeur consignée : `conforme` ou `ÉCART`. Un écart ne fait pas échouer l'ensemble,
  il signale que josh a changé de comportement, typiquement après une montée de version.

## Version de josh

Épinglée dans `versions.env` : `JOSH_TAG` (étiquette de l'image
`joshproject/josh-proxy`) et `JOSH_DIGEST` (empreinte de l'index multi-architecture).
Pour changer de version :

```bash
docker buildx imagetools inspect joshproject/josh-proxy:<tag>   # ligne « Digest: »
```

puis remplacer les deux valeurs dans `versions.env`. Pour un essai ponctuel sans
modifier le fichier :

```bash
JOSH_TAG=<tag> JOSH_DIGEST=sha256:<empreinte> tests/phase0/run.sh
```

Les autres images (serveur Git amont construit sur Alpine, passerelle nginx) sont
épinglées dans le même fichier. Si Alpine retire un jour les versions de paquets
épinglées (`APK_GIT`, `APK_LIGHTTPD`), la construction du serveur amont échoue :
mettre à jour ces deux valeurs.

## Ce que contient l'environnement

| Service | Rôle |
|---|---|
| `upstream` | Serveur Git amont : `git http-backend` derrière lighttpd. `/git/…` ouvert, `/private/…` protégé par le mot de passe du compte `svc`. |
| `josh` | `josh-proxy` **durci** : les variables `GIT_CONFIG_*` interdisent de demander un objet qui n'est pas une tête de la vue (voir scénario 12). Utilisé par tous les scénarios. |
| `josh-vanilla` | `josh-proxy` tel que livré, seulement pour comparaison dans le scénario 12. |
| `gateway` | Passerelle nginx de démonstration (scénario 10) : authentifie, impose le filtre, remplace l'identifiant par le jeton de service. |

## Scénarios

| N° | Vérifie |
|---|---|
| 01 | Une vue `::rh/` ne contient aucun objet d'un autre dossier (contenu, nom, message). |
| 02 | Deux vues composées de plusieurs chemins, avec exclusion d'un sous-chemin. |
| 03 | Messages de commit : commit entièrement caché, commit mixte. |
| 04 | Push depuis une vue : bon chemin, reste intact, pas de divergence. |
| 05 | Push vers un chemin caché : l'amont n'est jamais modifié. |
| 06 | Droit accordé en cours de route : coupure dans le temps, avance rapide, deux octrois successifs. |
| 07 | Push à travers une vue coupée dans le temps. |
| 08 | Révocation : clone neuf propre, comportement d'un clone existant. |
| 09 | Mêmes identifiants de commit, y compris après redémarrage à vide de josh. |
| 10 | Passerelle et jeton de service vers un amont protégé. |
| 11 | Temps du premier clone après démarrage à vide (~50 Mo). Mesure seulement. |
| 12 | Demande directe d'un objet caché par son identifiant. |
| 13 | Période sans aucun accès (`:rev(<G:empty,…)`), vue entièrement vide, droit retiré puis redonné. |
| 14 | « Tout sauf certains dossiers » (`:exclude[…]` seul), aussi combiné à la coupure dans le temps. |
| 15 | Dossier ouvert dans un dossier fermé, et exclusion puis ré-inclusion imbriquée. |
| 16 | Branches et étiquettes : toutes servies (filtrées) à travers une vue, fuite par une autre branche avec la coupure dans le temps, URL `@refs/heads/main`, push vers une autre branche. |
| 17 | Noms piégés poussés : fichier au nom d'un dossier caché (**écrase le dossier** avec `:exclude[::x/]`, pas avec `:exclude[::x]`), casse, lien symbolique, sous-module. |
| 18 | Vue épinglée sur un commit amont (`…git@<commit><filtre>.git`), push épinglé refusé si l'amont a bougé, amont avancé et conflit, `-o force`. |
| 19 | Limite des 32 paquets : reproduction, regroupement à chaud, redémarrage du conteneur (~30 s). |
| 20 | Formes de 14 et 15 avec les chemins cachés sans barre finale (mêmes vues, voisin au nom proche, fichier poussé au nom d'un dossier caché, aussi avec une inclusion sans barre finale) ; adresse épinglée combinée à la coupure dans le temps (clone, avance rapide, push accepté ou refusé, nom de référence annoncé). |
| 21 | Fichier déplacé d'un dossier ouvert vers un dossier fermé : `:rev(<C:exclude[…,::ancien/chemin],_:exclude[…])` efface ses anciennes versions pour qui ne lit pas la destination, borné dans le temps ; push, ancien clone, combinaison avec un autre octroi (ordre des bornes), deux fichiers à deux commits, dossier masqué fichier par fichier depuis la sortie de la commande de détection (fichier supprimé avant le déplacement resté visible), vue d'agent composée, `git mv` poussé à travers josh (renommage exact seul dans l'amont), réorganisation interne à un dossier caché sans effet sur l'identifiant de tête ; commande de détection des renommages exacts, insensible à `diff.renameLimit`. |
| 22 | Coût d'une restriction de dossier pour les copies existantes (~47 Mio, soit environ 50 Mo, 250 commits, dossier de ~10 % puis ~90 % du contenu) : temps, octets reçus, identifiants réécrits, réalignement (`pull --rebase`, `git pull` sans option avec et sans `pull.rebase true`, `rebase --onto`, correctif), nettoyage du disque. Mesure seulement. |

Les scénarios 16 à 22 commencent par un redémarrage à vide de josh, pour garder de la
marge sous la limite de paquets ci-dessous.

## Limite connue : nombre de paquets dans josh

Chaque clone et chaque push ajoutent un fichier de paquet (`.pack`) dans le dépôt
interne de josh (`/data/git/overlay`) : un par clone, deux par push. Au-delà de 32
paquets, **tout push** à travers josh échoue (`remote: … The slotmap turned out to be
too small with 32 entries`, push refusé « hook declined »), **alors que le commit est
déjà arrivé dans l'amont** ; les clones continuent de marcher. Scénario 19.

- `--gc` (déjà passé par l'image) regroupe au démarrage puis toutes les 60 minutes
  seulement : environ 16 pushs suffisent à dépasser la limite entre deux passages.
- Remède vérifié, sans arrêt de josh et sans changer les identifiants des vues, lancé
  en utilisateur `git` dans le conteneur :
  `GIT_ALTERNATE_OBJECT_DIRECTORIES=/data/git/mirror/objects git -C /data/git/overlay repack -d -n -l --cruft --no-write-bitmap-index`
  (la commande de `--gc`, plus le miroir déclaré comme réserve d'objets ; sans cette
  variable, un regroupement pendant une requête échoue parfois, sans dégât). Ne jamais lancer
  `git repack -a -d` sans `--cruft` : le dépôt interne n'a aucune branche, ses objets
  sont supprimés et josh ne sert plus rien.
- Redémarrer le conteneur (sans effacer `/data`) remet aussi à 1 paquet. Redémarrer
  seulement le processus `josh-proxy` arrête tout le conteneur (superviseur s6).
