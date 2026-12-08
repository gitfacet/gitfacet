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

## Limite connue : nombre de paquets dans josh

Chaque clone et chaque push ajoutent un fichier de paquet (`.pack`) dans le dépôt
interne de josh (`/data/git/overlay`). Au-delà de 32 paquets, **tout push** à travers
josh échoue (`remote: … The slotmap turned out to be too small with 32 entries`,
push refusé « hook declined ») ; les clones continuent de marcher. La maintenance
`--gc` de josh ne les regroupe pas assez vite. Une exécution complète monte à environ
23 paquets (le scénario 09 remet josh à zéro) : en ajoutant des scénarios, surveiller
cette marge, ou redémarrer josh à vide avant les scénarios de push.
