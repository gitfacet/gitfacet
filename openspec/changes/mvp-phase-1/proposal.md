## Why

Les documents de conception (`docs/`) décrivent une vision large (phases 1 à 3), avec des contradictions et 8 décisions ouvertes (`docs/decisions-a-trancher.md`). Deux bancs de test tournent désormais : `tests/phase0/` (20 scénarios sur josh-proxy, le serveur qui calcule les vues filtrées d'un dépôt Git) et `tests/idp/` (29 cas sur la vérification d'identité). Ils confirment une partie de la conception et en contredisent une autre : syntaxe de filtre, fuite par identifiant d'objet, push hors vue ignoré en silence, toutes les branches servies à travers une vue, dossier caché écrasable par un fichier du même nom, écriture forcée par une option de push, blocage des pushs après 32 fichiers de paquet. Ils ont aussi trouvé dans josh le moyen de lier la vue servie et l'écriture à la version des droits qui a servi au calcul (scénario 18). Reste à prouver le montage de la passerelle qui contrôle le push avant de l'écrire.

Cette proposition fixe un MVP (produit minimum utilisable) étroit, vérifiable et sans ambiguïté, à valider en réunion. Chaque choix structurant est rattaché à une décision ouverte dans `design.md`.

## What Changes

Le MVP livre **une seule image de conteneur** qui sert à chaque personne ou agent une vue filtrée du dépôt « cerveau d'entreprise », selon des droits écrits dans le dépôt lui-même.

- **Passerelle git-acl** : seul processus exposé. Elle vérifie l'identité, lit les droits dans l'historique de `main` du dépôt amont (le dépôt GitHub qui fait foi), calcule le filtre de la personne, relaie la lecture vers josh-proxy avec un jeton de service, et contrôle chaque push avant de l'écrire.
- **josh-proxy** : version épinglée, non modifiée, joignable seulement depuis l'intérieur du conteneur, avec trois réglages Git remis à faux pour fermer la fuite d'objets cachés (scénario 12), et entretenu par la passerelle pour que les pushs ne se bloquent pas (scénario 19). La passerelle lui demande toujours la vue d'un commit précis, celui qui a servi au calcul des droits (scénario 18), et ferme elle-même les failles de josh : autres branches, options de push, fichier au nom d'un dossier caché, push déclaré en échec mais écrit.
- **Format de permissions restreint** : sous-ensemble strict du format `version: 2` de `docs/permissions-spec.md`. Droits par dossier seulement. Tout ce que le MVP n'applique pas est **refusé à la validation**, jamais accepté puis ignoré.
- **Identité** : la seule preuve acceptée est un jeton d'identité signé par le fournisseur d'identité de l'entreprise (Google Workspace en production), présenté comme mot de passe Git. Une page web minimale de la passerelle permet de l'obtenir. Les agents utilisent le jeton de leur compte de service Google, déclaré dans le nouveau fichier `.org/agents.yaml`.
- **Lecture** : `clone`, `fetch`, `pull` sur la seule branche `main`. Un chemin n'est visible dans un commit que si la personne peut le lire à ce commit et à tous les suivants : rien d'antérieur à l'octroi d'un droit, et rien du passé d'un dossier fermé, même supprimé, renommé ou rouvert.
- **Écriture** : `push` direct sur `main` seulement, en avance rapide (le nouveau commit prolonge l'ancien sans réécriture), historique linéaire, sans option de push (`git push -o …` refusé), après contrôle des droits et du format de chaque commit, tout ou rien. Si `main` a bougé pendant le push, rien n'est écrit. Toute écriture non autorisée reçoit le même message, qui ne révèle pas si un chemin caché existe. Le résultat affiché est celui constaté dans le dépôt amont.

### Ce qui est prouvé et ce qui reste à prouver

- **Prouvé sur josh-proxy seul** (banc `tests/phase0/`, 20 scénarios) : vues filtrées par dossier, « tout sauf », dossier ouvert dans un dossier fermé, coupure dans le temps à l'octroi, révocation, identifiants stables, objets cachés inaccessibles une fois josh durci, vue d'un commit précis et push refusé si `main` a bougé, remède à la limite des paquets. Le banc prouve aussi les failles que la passerelle doit fermer (scénarios 05, 06, 16 à 19).
- **Prouvé sur l'identité** (banc `tests/idp/`, 29 cas) : vérification du jeton d'identité, sans secret ni état.
- **Reste à construire et à prouver** : toute la passerelle. D'abord le montage du push (recevoir, contrôler, transmettre à josh) à travers une vue coupée dans le temps (tâche 1, condition du Go) ; puis chaque exigence, dont le tableau de traçabilité de `design.md` dit laquelle est déjà couverte au niveau de josh.
- **BREAKING** (par rapport aux documents) : `files:`, `push_mode`, `history_on_grant`, `owners` (propriétaires de groupe) et le groupe `.org/groups/all.yaml` sont refusés ; `.org/` n'est modifiable que par les super-admins ; `GITHUB_REPO`, `GITHUB_TOKEN`, `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` sont renommés ; le jeu de données `brain/` doit être migré directement sur GitHub (`rh/grille-salaires.md` déplacé sous `rh/direction/`).

### Hors périmètre du MVP

| Élément | Comportement au MVP | Phase visée |
|---|---|---|
| Droits par fichier (`files:`) | refusé à la validation | 2 (si la décision n°1 le garde) |
| `push_mode` (passage obligé par une demande de fusion) | clé refusée à la validation | 2 |
| `history_on_grant` (historique complet à l'octroi) | clé refusée à la validation | 3 |
| Propriétaires de groupe (`owners`) | clé refusée ; `.org/` modifié par les super-admins | 2 si besoin |
| Branches autres que `main`, étiquettes, commits de fusion | non annoncés en lecture, refusés au push | 2 |
| Options de push (`git push -o …`) | push refusé | non prévue |
| Commande `explain` et interface web au-delà de la page de connexion | absentes | 2 |
| Assistant d'identifiants Git (renouvellement automatique du jeton) | absent ; copier-coller du jeton depuis la page | 1 bis (première suite) |
| Identités externes au domaine, second domaine | refusées | à décider (décision n°5) |
| Gros fichiers (Git LFS, l'extension Git pour gros fichiers ; stockage objet) | demandes LFS refusées (HTTP 404) ; push de plus de 50 Mo refusé | 3 |
| Cache persistant (sauvegarde du dossier temporaire) | absent | 3 |
| Purge du poste client après révocation | impossible côté serveur ; documentée | non prévue |
| Bibliothèque `josh-core` embarquée | absente ; josh-proxy utilisé tel quel | évolution après MVP |
| Relance automatique d'un push refusé pour cause de concurrence | absente | 2 |

## Capabilities

### New Capabilities
- `format-permissions` : syntaxe et validation des fichiers `.org/admins.yaml`, `.org/groups/<nom>.yaml`, `.org/agents.yaml` et `.permissions`.
- `resolution-droits` : calcul du rôle effectif d'une identité sur un chemin, règles propres à `.org/` et aux fichiers `.permissions`, ensemble des lecteurs d'un chemin.
- `identite` : vérification du jeton d'identité, correspondance email → identifiant, table des agents, page de connexion.
- `vue-filtree` : ce que `clone`, `fetch` et `pull` montrent et ne montrent pas, règle de visibilité commit par commit, révocation.
- `controle-push` : contrôles appliqués avant toute écriture dans le dépôt amont.
- `image-deployable` : contenu, configuration, démarrage, points de contrôle, entretien de josh-proxy et journalisation de l'image.

### Modified Capabilities
(aucune : `openspec/specs/` est vide)

## Impact

- **Code** : tout est à écrire (passerelle, image). Les bancs `tests/phase0/` et `tests/idp/` restent la référence et sont étendus.
- **Données** : `brain/` doit être migré au format MVP en un seul commit fait directement sur GitHub par un super-admin (retrait de `files:`, `push_mode`, `owners`, `.org/groups/all.yaml` ; ajout de `antoine` aux super-admins, de `.org/agents.yaml` et de `rh/direction/` ; mise à jour de `brain/company-brain/SKILL.md`).
- **Documents** : `docs/permissions-spec.md`, `docs/permissions.schema.json`, `docs/protocol.md`, `docs/architecture.md`, `docs/roadmap.md` et `README.md` divergent de cette proposition sur les points listés dans `design.md` (section « Écarts avec les documents existants ») ; ils seront alignés après la réunion. Les résultats du banc josh, eux, sont déjà repris dans `docs/roadmap.md`, `docs/permissions-spec.md` (garde-fous) et `docs/architecture.md`.
- **Déploiement** : prérequis côté GitHub (accès direct réservé aux super-admins et au jeton de service, règle « historique linéaire » sur `main`, jeton de service à droits minimaux) et côté Google (un client OAuth, c'est-à-dire l'application déclarée chez Google pour la connexion, de type « application web », avec l'adresse de retour de la passerelle). Détail : `design.md`, section « Prérequis de déploiement ».
- **Dépôt** : sort de `examples/`, `site/` et `web/` à trancher (décisions n°6 et n°7).
