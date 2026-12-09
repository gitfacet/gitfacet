## Why

**Le problème.** L'entreprise veut un seul dépôt Git qui sert de « cerveau d'entreprise » (documents, décisions, consignes pour les agents), mais tout le monde ne doit pas tout lire : la grille des salaires est réservée à la direction RH, un agent automatique ne doit voir que son dossier. GitHub ne sait donner des droits que sur un dépôt entier. git-acl est une passerelle placée devant le dépôt : chaque personne ou agent clone la même adresse et reçoit une version du dépôt réduite à ce qu'il a le droit de lire, et ne peut écrire que là où il en a le droit.

**Pourquoi maintenant.** Les documents de conception (`docs/`) décrivent une vision large en trois phases, avec des contradictions et huit décisions ouvertes (`docs/decisions-a-trancher.md`). Deux bancs de test ont depuis vérifié sur le vrai logiciel ce qui tient et ce qui ne tient pas : `tests/phase0/` (20 scénarios sur josh-proxy, le logiciel libre qui calcule les versions filtrées d'un dépôt) et `tests/idp/` (29 cas sur la vérification d'identité). L'idée centrale tient ; plusieurs comportements dangereux de josh-proxy sont identifiés et doivent être fermés par la passerelle. Il est temps de fixer un premier produit étroit, sans ambiguïté, et de le valider en réunion avant d'écrire du code.

Cette proposition fixe ce MVP (produit minimum utilisable). Chaque choix structurant est rattaché à une décision dans `design.md`.

## What Changes

Le MVP livre **une seule image de conteneur** qui sert à chaque personne ou agent une vue filtrée du dépôt « cerveau d'entreprise », selon des droits écrits dans le dépôt lui-même.

- **Passerelle git-acl** : seul programme joignable de l'extérieur. Elle vérifie l'identité, lit les droits dans l'historique de `main` du dépôt amont (le dépôt GitHub qui fait foi), calcule ce que la personne peut voir, fait servir cette vue par josh-proxy, et contrôle chaque push avant de l'écrire.
- **josh-proxy** : version figée, non modifiée, enfermée dans le conteneur et durcie. La passerelle ferme elle-même les failles que les tests y ont trouvées : autres branches servies, options de push dangereuses, fichier qui écrase un dossier caché, push annoncé en échec mais écrit (détail : `design.md`, section 3).
- **Format de permissions restreint** : sous-ensemble strict du format `version: 2` de `docs/permissions-spec.md`. Droits par dossier seulement. Tout ce que le MVP n'applique pas est **refusé à la validation**, jamais accepté puis ignoré.
- **Identité** : la seule preuve acceptée est un jeton d'identité signé par Google Workspace, collé comme mot de passe Git. Une page web minimale de la passerelle permet de l'obtenir. Les agents utilisent le jeton de leur compte de service Google, déclaré dans le nouveau fichier `.org/agents.yaml`.
- **Lecture** : `clone`, `fetch`, `pull` sur la seule branche `main`. Une personne ne voit un fichier dans un commit que si elle avait le droit de le lire à ce moment-là **et** l'a gardé depuis sans interruption. Exemple : carole devient directrice RH au commit G ; elle voit `rh/direction/` à partir de G, dans son état à G, mais rien des versions antérieures ni des messages des commits qui ne touchaient que ce dossier avant G. De même, rien du passé d'un dossier fermé n'apparaît, même s'il est ensuite supprimé, renommé ou rouvert.
- **Écriture** : `push` direct sur `main` seulement, en avance rapide (le nouveau commit prolonge l'ancien sans réécriture), historique linéaire, sans option de push, après contrôle des droits et du format de chaque commit, tout ou rien. Si `main` a bougé pendant le push, rien n'est écrit. Toute écriture non autorisée reçoit le même code et le même message, qui ne disent ni le rôle de la personne ni si le chemin existe. Le résultat affiché est celui constaté dans le dépôt amont.

### Limites assumées

La réunion doit accepter ces limites, inhérentes au produit ou au MVP (détail : `design.md`, section 7, « Limites connues ») :

1. **Commit mixte fait hors passerelle** : un commit fait directement sur GitHub qui touche un dossier caché et un dossier visible apparaît avec son message en entier chez tous les lecteurs du dossier visible.
2. **Fichier déplacé vers un dossier fermé** : ses anciennes versions restent visibles à l'ancien emplacement chez ceux qui le lisaient. Un contenu confidentiel doit être créé directement dans un dossier fermé.
3. **Restreindre un dossier** réécrit l'historique dans le clone de chacun de ses anciens lecteurs (mise à jour forcée).
4. **Contenu déjà cloné** : après retrait d'un droit, ce qui a été téléchargé reste sur le poste ; le serveur ne peut ni l'effacer ni le vérifier.
5. **Nom caché devinable** : une personne qui a le droit d'écrire dans un dossier peut tester si un nom caché existe dans ce dossier (son push y est refusé, ailleurs accepté).
6. **Commits faits directement sur GitHub** : ils échappent à tous les contrôles du push ; seuls les super-admins doivent pouvoir le faire.
7. **Limites de taille de GitHub** : la passerelle applique les mêmes seuils de refus que GitHub, ni plus ni moins (fichier de plus de 100 Mio, push de plus de 2 Gio ; 1 Mio = 1 048 576 octets, 1 Gio = 1 024 Mio). Sans Git LFS, un fichier plus gros ne peut pas être stocké, comme sur GitHub. Aucun plafond propre au produit sur le contenu du dépôt (décision D26 de `design.md`, tranchée par Antoine le 9/12/2026). Seule limite propre : 64 Kio (65 536 octets ; 1 Kio = 1 024 octets) par fichier de droits, soit environ 4 000 membres par groupe ou de l'ordre de 800 à 1 000 agents au total (D27, gardée par Antoine le 9/12/2026).

### Ce qui est prouvé et ce qui reste à prouver

Les tests prouvent le comportement de josh-proxy et des contrôles d'identité de référence ; **rien du produit lui-même n'est encore construit ni prouvé**.

- **Prouvé sur josh-proxy seul** (banc `tests/phase0/`, 20 scénarios) : vues filtrées par dossier, « tout sauf », dossier ouvert dans un dossier fermé, coupure dans le temps à l'octroi, révocation, identifiants de commit stables, objets cachés inaccessibles une fois josh durci, vue d'un commit précis et push refusé si `main` a bougé, remède à la limite de 32 fichiers de paquet. Le banc prouve aussi les failles que la passerelle doit fermer (scénarios 05, 06, 16 à 19).
- **Prouvé sur l'identité** (banc `tests/idp/`, 29 cas, faux fournisseur d'identité) : vérification du jeton, sans secret ni état, par un vérificateur de référence qui n'est pas encore la passerelle.
- **Reste à construire et à prouver** : toute la passerelle. D'abord le montage du push (recevoir, contrôler, transmettre à josh) à travers une vue coupée dans le temps (tâche 1, condition pour continuer) ; puis chaque exigence, dont le tableau de traçabilité de `design.md` dit laquelle est déjà couverte au niveau de josh.
- **BREAKING** (par rapport aux documents) : `files:`, `push_mode`, `history_on_grant`, `owners` (propriétaires de groupe) et le groupe `.org/groups/all.yaml` sont refusés ; `.org/` n'est modifiable que par les super-admins ; `GITHUB_REPO`, `GITHUB_TOKEN`, `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` sont renommés ; le jeu de données d'exemple `brain/` doit être migré directement sur GitHub (`rh/grille-salaires.md` déplacé sous `rh/direction/`).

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
| Gros fichiers (Git LFS, l'extension Git pour gros fichiers ; stockage objet) | demandes LFS refusées (HTTP 404) ; seuils de refus de GitHub : fichier de plus de 100 Mio, push de plus de 2 Gio | 3 |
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
- `image-deployable` : contenu, configuration, démarrage, adresses servies, points de contrôle, entretien de josh-proxy et journalisation de l'image.

### Modified Capabilities
(aucune : `openspec/specs/` est vide)

## Impact

- **Code** : tout est à écrire (passerelle, image). Les bancs `tests/phase0/` et `tests/idp/` restent la référence et sont étendus.
- **Données** : `brain/` est un jeu de données d'exemple rangé dans ce dépôt ; le dépôt amont réel du premier déploiement reste à désigner (question T6 de `design.md`). `brain/` doit être migré au format MVP en un seul commit fait directement sur GitHub par un super-admin : retrait de `files:`, `push_mode`, `owners` et `.org/groups/all.yaml` ; ajout de `antoine` aux super-admins, de `.org/agents.yaml`, de `"agent-brain": read` dans `company-brain/.permissions` et de `rh/direction/` ; mise à jour de `brain/company-brain/SKILL.md`.
- **Documents** : `docs/permissions-spec.md`, `docs/permissions.schema.json`, `docs/protocol.md`, `docs/architecture.md`, `docs/roadmap.md` et `README.md` divergent de cette proposition sur les points listés dans `design.md` (section « Écarts avec les documents existants ») ; ils seront alignés après la réunion. Les résultats du banc josh, eux, sont déjà repris dans `docs/roadmap.md`, `docs/permissions-spec.md` (garde-fous) et `docs/architecture.md`.
- **Déploiement** : prérequis côté GitHub (accès direct réservé aux super-admins et au jeton de service, règle « historique linéaire » sur `main`, jeton de service à droits minimaux) et côté Google (un client OAuth, c'est-à-dire l'application déclarée chez Google pour la connexion, de type « application web » ; comptes de service des agents dans un projet de l'entreprise, sans clé exportée, avec la liste nominative de qui peut les utiliser). Détail : `design.md`, section « Prérequis de déploiement ».
- **Dépôt** : sort de `examples/`, `site/` et `web/` à trancher (question T7 de `design.md`).
- **Questions à trancher en réunion** : six, avec options et recommandation (`design.md`, section 12) ; celle des limites chiffrées est tranchée (D26).
