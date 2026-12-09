## Why

**Le problème.** L'entreprise veut un seul dépôt Git qui sert de « cerveau d'entreprise » (documents, décisions, consignes pour les agents), mais tout le monde ne doit pas tout lire : la grille des salaires est réservée à la direction RH, un agent automatique ne doit voir que son dossier. GitHub ne sait donner des droits que sur un dépôt entier. git-acl est une passerelle placée devant le dépôt : chaque personne ou agent clone la même adresse et reçoit une version du dépôt réduite à ce qu'il a le droit de lire, et ne peut écrire que là où il en a le droit.

**Pourquoi maintenant.** Les documents de conception (`docs/`) décrivent une vision large en trois phases, avec des contradictions et huit décisions ouvertes (`docs/decisions-a-trancher.md`). Deux bancs de test ont depuis vérifié sur le vrai logiciel ce qui tient et ce qui ne tient pas : `tests/phase0/` (22 scénarios sur josh-proxy, le logiciel libre qui calcule les versions filtrées d'un dépôt) et `tests/idp/` (29 cas sur la vérification d'identité). L'idée centrale tient ; plusieurs comportements dangereux de josh-proxy sont identifiés et doivent être fermés par la passerelle. Il est temps de fixer un premier produit étroit, sans ambiguïté, et de le valider en réunion avant d'écrire du code.

Cette proposition fixe ce MVP (produit minimum utilisable). Chaque choix structurant est rattaché à une décision dans `design.md`.

## What Changes

Le MVP livre **une seule image de conteneur** qui sert à chaque personne ou agent une vue filtrée du dépôt « cerveau d'entreprise », selon des droits écrits dans le dépôt lui-même.

**Trois briques, actées par l'échange d'architecture du 9/12/2026** (détail : `design.md`, section 3) : le **proxy** (la passerelle, sur le serveur de l'organisation, qui relaie vers GitHub ; langage : Rust évoqué, à confirmer, question T2), la **brique d'identité** (appelée par le proxy à chaque requête : « prends ce jeton et dis-moi qui a fait la requête ») et la **CLI** (outil en ligne de commande inspiré de celui de GitHub, qui se connecte à une passerelle désignée par son domaine et fournit le jeton à `git`). La première chose à construire est la CLI avec le fournisseur d'identité trivial `dev`.

- **Passerelle git-acl** : seul programme joignable de l'extérieur. Elle vérifie l'identité, lit les droits dans l'historique de `main` du dépôt amont (le dépôt GitHub qui fait foi), calcule ce que la personne peut voir, fait servir cette vue par josh-proxy, et contrôle chaque push avant de l'écrire.
- **josh-proxy** : version figée, non modifiée, enfermée dans le conteneur et durcie. La passerelle ferme elle-même les failles que les tests y ont trouvées : autres branches servies, options de push dangereuses, fichier qui écrase un dossier caché, push annoncé en échec mais écrit (détail : `design.md`, section 3).
- **Format de permissions restreint** : sous-ensemble strict du format `version: 2` de `docs/permissions-spec.md`. Droits par dossier seulement. Tout ce que le MVP n'applique pas est **refusé à la validation**, jamais accepté puis ignoré.
- **Identité** : une brique interchangeable derrière une interface unique (acté le 9/12/2026) : elle reçoit le jeton que `git` présente comme mot de passe et rend une identité ou un refus ; elle ne décide d'aucun droit. Deux fournisseurs, choisis par `IDENTITY_PROVIDER` (nom proposé) : **`oidc`**, par défaut, où la seule preuve acceptée est un jeton d'identité signé par Google Workspace, obtenu sur une page web minimale de la passerelle, les agents utilisant le jeton de leur compte de service Google ; et **`dev`**, pour le développement et les démonstrations locales, où le jeton est l'identifiant lui-même, jamais actif par défaut et signalé partout. Avec les deux, un agent doit être déclaré dans le nouveau fichier `.org/agents.yaml`. La règle « aucun mode test dans le produit » est amendée en conséquence (D32).
- **Lecture** : `clone`, `fetch`, `pull` sur la seule branche `main`. Une personne ne voit un fichier dans un commit que si elle avait le droit de le lire à ce moment-là **et** l'a gardé depuis sans interruption. Exemple : carole devient directrice RH au commit G ; elle voit `rh/direction/` à partir de G, dans son état à G, mais rien des versions antérieures ni des messages des commits qui ne touchaient que ce dossier avant G. De même, rien du passé d'un dossier fermé n'apparaît, même s'il est ensuite supprimé, renommé ou rouvert, et les anciennes versions d'un fichier déplacé vers un dossier qu'elle ne lit pas sont masquées.
- **Écriture** : `push` direct sur `main` seulement, en avance rapide (le nouveau commit prolonge l'ancien sans réécriture), historique linéaire, sans option de push, après contrôle des droits et du format de chaque commit, tout ou rien. Si `main` a bougé pendant le push, rien n'est écrit. Toute écriture non autorisée reçoit le même code et le même message, qui ne disent ni le rôle de la personne ni si le chemin existe. Le résultat affiché est celui constaté dans le dépôt amont. Un commit doit toucher des chemins qui ont tous les mêmes lecteurs, sauf s'il ne fait que déplacer des fichiers vers des lecteurs inclus dans ceux de l'ancien emplacement. Après la mise en service, la passerelle est la seule à écrire sur `main`.

### Limites assumées

Antoine a tranché le 9/12/2026 les limites 2, 4, 5 et 6, et refusé la limite 1 sous sa forme « commit fait directement sur GitHub » ; la limite 1 sous sa forme de fonctionnement normal, la limite 3, la limite 8 et la limite résiduelle « déplacement non détecté » attendent sa confirmation (détail : `design.md`, section 7, « Limites connues », et section 12) :

1. **Message d'un commit devenu mixte — à confirmer par Antoine** : un commit accepté au push, parce que ses chemins avaient alors les mêmes lecteurs, devient « mixte » (il touche un chemin caché et un chemin visible) quand un dossier est restreint ou un fichier déplacé plus tard ; il reste visible, réduit à ses changements visibles, avec son message d'origine, chez ceux qui lisent encore l'un de ses chemins (constaté au scénario 21). Le contrôle du push ne compare que les lecteurs du moment. La forme « commit mixte fait directement sur GitHub » est refusée par Antoine : une règle de branche GitHub réserve l'écriture sur `main` à la passerelle (D30), sauf levée volontaire par un administrateur du dépôt GitHub.
2. **Fichier déplacé vers un dossier fermé — refusée** : ses anciennes versions sont masquées à l'ancien emplacement pour ceux qui ne lisent pas le nouveau (D28), à condition que le déplacement soit un renommage exact (chemin changé, contenu identique). Pour que ce geste reste possible, un commit fait uniquement de tels déplacements est accepté au push vers des lecteurs inclus dans ceux de l'ancien emplacement (D29). **Limite résiduelle, à confirmer par Antoine** : un déplacement non détecté (renommage avec modification, suppression puis ajout, copie puis suppression) laisse l'ancien historique visible ; le geste documenté est `git mv` seul, puis la modification dans un commit suivant.
3. **Restreindre un dossier — acceptation attendue** : l'historique est réécrit dans la copie de chacun de ses anciens lecteurs (mise à jour forcée), et chaque copie retélécharge presque toute sa vue, autant qu'un clone neuf (scénario 22 : 43 Mio, soit environ 45 Mo, reçus sur un dépôt de 47 Mio, soit environ 50 Mo, quand le dossier caché fait environ 10 % du contenu ; 1 Mio = 1 048 576 octets). Une copie avec des commits locaux doit être réalignée (commandes dans `design.md`, section 7).
4. **Contenu déjà cloné — acceptée** : après retrait d'un droit, ce qui a été téléchargé reste sur le poste ; le serveur ne peut ni l'effacer ni le vérifier.
5. **Nom caché devinable — acceptée** : une personne qui a le droit d'écrire dans un dossier peut tester si un nom caché existe dans ce dossier (son push y est refusé, ailleurs accepté).
6. **Commits faits directement sur GitHub — acceptée sous forme résiduelle** : ils échappent à tous les contrôles du push, mais la règle de branche (D30) les réserve à une levée volontaire par un administrateur du dépôt GitHub (procédure de secours), constatable après coup, pas empêchable.
7. **Limites de taille de GitHub** : la passerelle applique les mêmes seuils de refus que GitHub, ni plus ni moins (fichier de plus de 100 Mio, push de plus de 2 Gio ; 1 Mio = 1 048 576 octets, 1 Gio = 1 024 Mio). Sans Git LFS, un fichier plus gros ne peut pas être stocké, comme sur GitHub. Aucun plafond propre au produit sur le contenu du dépôt (décision D26 de `design.md`, tranchée par Antoine le 9/12/2026). Seule limite propre : 64 Kio (65 536 octets ; 1 Kio = 1 024 octets) par fichier de droits, soit environ 4 000 membres par groupe ou de l'ordre de 800 à 1 000 agents au total (D27, gardée par Antoine le 9/12/2026).
8. **La disparition d'un fichier déplacé révèle qu'il existe encore — à confirmer par Antoine** : quand un fichier est déplacé vers un dossier fermé, ses anciens lecteurs le voient disparaître de tout leur passé (historique réécrit), alors qu'une simple suppression laisserait un commit de suppression visible. Ils peuvent en déduire que le fichier existe toujours, à un endroit qu'ils ne lisent pas, sans apprendre ni son contenu ni où il se trouve. C'est la conséquence directe du masquage demandé à la limite 2.

### Ce qui est prouvé et ce qui reste à prouver

Les tests prouvent le comportement de josh-proxy et des contrôles d'identité de référence ; **rien du produit lui-même n'est encore construit ni prouvé**.

- **Prouvé sur josh-proxy seul** (banc `tests/phase0/`, 22 scénarios) : vues filtrées par dossier, « tout sauf », dossier ouvert dans un dossier fermé, coupure dans le temps à l'octroi, révocation, identifiants de commit stables, objets cachés inaccessibles une fois josh durci, vue d'un commit précis et push refusé si `main` a bougé, remède à la limite de 32 fichiers de paquet, masquage des anciennes versions d'un fichier déplacé, y compris dossier masqué fichier par fichier, vue d'agent composée, déplacement poussé à travers josh et réorganisation interne à un dossier caché sans effet sur la vue (scénario 21), coût d'une restriction de dossier (scénario 22). Le banc prouve aussi les failles que la passerelle doit fermer (scénarios 05, 06, 16 à 19).
- **Prouvé sur l'identité** (banc `tests/idp/`, 29 cas, faux fournisseur d'identité) : vérification du jeton du fournisseur `oidc`, sans secret ni état, par un vérificateur de référence qui n'est pas encore la passerelle. Le fournisseur `dev` et l'interface de la brique sont à tester (tâches E.4, E.5).
- **Reste à construire et à prouver** : toute la passerelle. D'abord un proxy minimal avec le fournisseur `dev` et la CLI (étape E de `tasks.md`, ordre acté le 9/12/2026), puis le montage du push (recevoir, contrôler, transmettre à josh) à travers une vue coupée dans le temps (tâche 1, condition pour continuer) ; puis chaque exigence, dont le tableau de traçabilité de `design.md` dit laquelle est déjà couverte au niveau de josh.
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
| CLI (connexion, déconnexion, « qui suis-je », assistant d'identifiants de git) | **dans le MVP**, construite en premier avec le fournisseur `dev` ; avec `oidc`, obtention et renouvellement du jeton par la CLI : question T12 | 1 |
| Fournisseur OpenID Connect générique (Clerk, Auth0, Okta, Microsoft Entra, Keycloak) | absent ; `oidc` limité à Google | évolution (`design.md`, section 3) |
| Fournisseur d'identité « appel externe » (vérification écrite par celui qui déploie) | absent | étape suivante recommandée (question T10) |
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
- `identite` : interface de la brique d'identité et frontière avec le reste de la passerelle ; fournisseur `dev` et ses garde-fous ; fournisseur `oidc` : vérification du jeton d'identité, correspondance email → identifiant, page de connexion ; agents déclarés dans `.org/agents.yaml`.
- `vue-filtree` : ce que `clone`, `fetch` et `pull` montrent et ne montrent pas, règle de visibilité commit par commit, révocation.
- `controle-push` : contrôles appliqués avant toute écriture dans le dépôt amont.
- `image-deployable` : contenu, configuration, démarrage, adresses servies, points de contrôle, entretien de josh-proxy et journalisation de l'image.

### Modified Capabilities
(aucune : `openspec/specs/` est vide)

## Impact

- **Code** : tout est à écrire (passerelle, image). Les bancs `tests/phase0/` et `tests/idp/` restent la référence et sont étendus.
- **Données** : `brain/` est un jeu de données d'exemple rangé dans ce dépôt ; le dépôt amont réel du premier déploiement reste à désigner (question T6 de `design.md`). `brain/` doit être migré au format MVP en un seul commit fait directement sur GitHub par un super-admin : retrait de `files:`, `push_mode`, `owners` et `.org/groups/all.yaml` ; ajout de `antoine` aux super-admins, de `.org/agents.yaml`, de `"agent-brain": read` dans `company-brain/.permissions` et de `rh/direction/` ; mise à jour de `brain/company-brain/SKILL.md`.
- **Documents** : `docs/permissions-spec.md`, `docs/permissions.schema.json`, `docs/protocol.md`, `docs/architecture.md`, `docs/roadmap.md` et `README.md` divergent de cette proposition sur les points listés dans `design.md` (section « Écarts avec les documents existants ») ; ils seront alignés après la réunion. Les résultats du banc josh, eux, sont déjà repris dans `docs/roadmap.md`, `docs/permissions-spec.md` (garde-fous) et `docs/architecture.md`.
- **Déploiement** : prérequis côté GitHub (règle de branche sur `main` qui réserve l'écriture à la seule identité de la passerelle, avec historique linéaire, D30 ; lecture du dépôt GitHub réservée aux super-admins et à la passerelle ; identité de la passerelle limitée au seul dépôt, sa forme étant la question T8) ; ordre de mise en service : commit de migration fait directement sur GitHub, puis activation de la règle de branche, puis démarrage de la passerelle ; procédure de secours pour une correction directe exceptionnelle. Prérequis côté Google, pour le fournisseur `oidc` (un client OAuth, c'est-à-dire l'application déclarée chez Google pour la connexion, de type « application web » ; comptes de service des agents dans un projet de l'entreprise, sans clé exportée, avec la liste nominative de qui peut les utiliser). Détail : `design.md`, section « Prérequis de déploiement ».
- **Dépôt** : sort de `examples/`, `site/` et `web/` à trancher par Étienne, plus tard (question T7 de `design.md`).
- **Questions à trancher** : neuf, T1, T2, T6, T7, T8, T9, et T10 à T12 issues de l'échange du 9/12/2026 (forme technique de la brique d'identité, garde-fou supplémentaire de `dev`, périmètre de la CLI), avec options et recommandation (`design.md`, section 12) ; T3, T4 et les limites chiffrées (D26) sont tranchées.
