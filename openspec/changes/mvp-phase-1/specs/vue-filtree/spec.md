## Purpose

Définir ce qu'une identité reçoit quand elle lit le dépôt avec `git clone`, `git fetch` ou `git pull` à travers la passerelle : quelles références, quels fichiers, quels commits, quels objets, depuis quand, et ce qui se passe quand un droit est accordé ou retiré. Dire aussi ce que le produit ne peut pas garantir sur le poste de la personne.

Termes : un « objet » Git est un élément stocké dans un dépôt (contenu de fichier, liste d'un dossier, commit) ; son « identifiant » est une empreinte de 40 caractères calculée sur son contenu. La « vue » d'une identité est le dépôt filtré qu'elle reçoit ; ses commits ont des identifiants propres à la vue. josh-proxy est le logiciel placé derrière la passerelle qui calcule les vues ; un « filtre » est l'expression qui lui dit quoi garder. L'« état des droits » d'un commit est le contenu de ses fichiers de droits (`.org/` et les `.permissions`) ; les états des droits de `main` se lisent en suivant le premier parent de chaque commit, de la racine de l'historique jusqu'à la tête. Un « dossier à droits propres » est un dossier qui porte un `.permissions` dans au moins un état des droits de cet historique, même s'il n'en porte plus à la tête. Une « période » du filtre d'une identité commence à chaque commit où un nouveau chemin devient visible pour elle. Un « dossier fermé » est un dossier dont le `.permissions` contient `inherit: false`. « Avance rapide » (fast-forward) : la nouvelle version prolonge l'historique déjà reçu sans le réécrire. « Mise à jour forcée » (forced update) : l'historique reçu est remplacé. Une « opération Git » est un `clone`, `fetch` ou `push` complet (capacité `resolution-droits`). Codes HTTP cités : 403 interdit, 404 introuvable, 503 service indisponible.

Les numéros entre parenthèses renvoient à `tests/phase0/scenarios/NN-…`. Jeu de référence : `brain/` migré, décrit dans la capacité `resolution-droits`. Adresse du dépôt dans les exemples : `https://git.acme.test/company-brain.git`.

## ADDED Requirements

### Requirement: Adresse unique du dépôt
La passerelle SHALL servir le dépôt à la seule adresse `/<nom>.git`, où `<nom>` est le dernier segment de `UPSTREAM_REPO_URL` sans `.git`. Toute adresse qui commence par `/<nom>.git` sans être l'une des trois adresses Git de l'exigence « Adresses servies » (capacité `image-deployable`), y compris une syntaxe de filtre josh (`:/`, `::`, `:[`) et Git LFS (`/<nom>.git/info/lfs/…`), MUST recevoir HTTP 404 après authentification (HTTP 401 sans jeton valide).

#### Scenario: filtre choisi dans l'adresse (10)
- **WHEN** alice lance `git clone https://git.acme.test/company-brain.git:/.git` avec un jeton valide
- **THEN** la passerelle répond HTTP 404 et `git` affiche `repository not found`

### Requirement: Branche main seule
La passerelle SHALL construire elle-même la liste des références annoncées au client : exactement `HEAD` et `refs/heads/main`, quelles que soient les branches et étiquettes du dépôt amont. Toute autre référence MUST rester invisible et impossible à demander. josh, lui, annonce et sert à travers une vue toutes les branches et étiquettes, et une branche non fusionnée échappe à la coupure dans le temps (scénario 16).

#### Scenario: références annoncées (16)
- **GIVEN** le dépôt amont contient aussi une branche `brouillon` et une étiquette `v1`
- **WHEN** bob lance `git ls-remote https://git.acme.test/company-brain.git`
- **THEN** la sortie contient exactement `HEAD` et `refs/heads/main`

#### Scenario: branche non fusionnée et coupure dans le temps (16)
- **GIVEN** une branche `brouillon`, créée avant l'octroi de `rh/direction/` à carole au commit G et jamais fusionnée, modifie `rh/direction/grille-salaires.md`
- **WHEN** carole clone puis lance `git fetch origin brouillon`
- **THEN** le fetch échoue, et aucun objet de son clone ne contient de contenu de `rh/direction/` antérieur à G

### Requirement: Règle de visibilité
Un chemin SHALL être visible dans un commit de la vue d'une identité si et seulement si elle a le droit de le lire (rôle au moins `read`, capacité `resolution-droits`) dans l'état des droits de ce commit **et** dans tous les états des droits suivants jusqu'à la tête. La passerelle MUST tenir compte de tous les dossiers à droits propres de l'historique, pas seulement de ceux de la tête. Ainsi rien d'antérieur à un octroi n'est montré, ni rien d'une période d'accès interrompue.

#### Scenario: carole devient directrice RH (06)
- **GIVEN** carole est ajoutée à `.org/groups/rh-directors.yaml` au commit G, alors que `rh/direction/grille-salaires.md` a déjà trois versions
- **WHEN** carole clone
- **THEN** `git log -- rh/direction` commence au commit G et ne montre que la version présente à G
- **AND** aucun objet local ne contient les deux versions antérieures, ni le message d'un commit qui ne touchait que `rh/direction/` avant G

#### Scenario: dossier fermé supprimé
- **GIVEN** `rh/direction/` (en `inherit: false`) a eu trois versions de `grille-salaires.md`, puis carole supprime tout le dossier au commit S
- **WHEN** claire, qui lit `rh/` mais n'a jamais lu `rh/direction/`, clone
- **THEN** aucun objet de son clone ne contient une version de `grille-salaires.md` ni le nom `direction` sous `rh/`

#### Scenario: .permissions d'un dossier fermé supprimé
- **GIVEN** carole supprime seulement `rh/direction/.permissions` au commit S, ce qui ouvre `rh/direction/` à `@all` par héritage de `rh/`
- **WHEN** claire clone
- **THEN** `rh/direction/` apparaît à partir du commit S, dans son état à S
- **AND** aucune version antérieure à S de son contenu, ni aucun message d'un commit antérieur qui ne touchait que ce dossier, n'est présent

#### Scenario: dossier fermé renommé
- **GIVEN** carole renomme `rh/direction/` en `rh/comite/` au commit S, `.permissions` compris
- **WHEN** claire clone
- **THEN** ni `rh/direction/` ni `rh/comite/` n'apparaissent dans aucun commit de sa vue

#### Scenario: dossier fermé ouvert
- **GIVEN** carole remplace `inherit: false` par `inherit: true` dans `rh/direction/.permissions` au commit O
- **WHEN** claire clone
- **THEN** `rh/direction/` apparaît à partir du commit O seulement, dans son état à O

#### Scenario: octroi, révocation puis nouvel octroi (13)
- **GIVEN** carole lit `rh/direction/` à partir du commit G1, en est retirée au commit R, puis y est remise au commit G2
- **WHEN** carole clone
- **THEN** `rh/direction/` apparaît au commit G2, dans son état à G2
- **AND** aucun commit de `rh/direction/` antérieur à G2 n'est présent : ni contenu de la période G1 à R, ni message d'un commit de G1 à G2 ; un fichier écrit entre R et G2 et toujours présent à G2 apparaît seulement dans son état à G2

### Requirement: Contenu de la vue
La vue SHALL contenir les chemins visibles selon la règle de visibilité, à leurs vrais chemins, plus `.org/` si l'identité est une personne humaine, dans chaque commit à partir du premier état des droits valide de l'historique (capacité `resolution-droits`). Elle MUST NOT contenir d'objet d'un chemin non visible : ni contenu, ni nom de fichier ou de dossier, ni message d'un commit qui ne touche que des chemins non visibles.

#### Scenario: vue de claire (01, 02)
- **WHEN** claire clone
- **THEN** son clone contient `/.permissions`, `.org/…`, `company-brain/…`, `dev/…`, `rh/.permissions` et `rh/politique-rh.md`
- **AND** la liste de tous les objets de son clone (`git rev-list --all --objects`) ne contient aucun chemin sous `rh/direction/`, et aucun objet local ne contient le texte de `grille-salaires.md`

#### Scenario: vue d'un agent (01)
- **WHEN** `agent-brain` clone
- **THEN** son clone ne contient que `company-brain/.permissions` et `company-brain/SKILL.md`

#### Scenario: commit entièrement caché (03)
- **GIVEN** carole a fait un commit qui ne modifie que `rh/direction/grille-salaires.md`
- **WHEN** bob lance `git log`
- **THEN** ce commit et son message n'apparaissent pas

### Requirement: Commit mixte visible en entier
Un commit qui modifie au moins un chemin visible SHALL apparaître, réduit à ses changements visibles, avec son message, son auteur et sa date d'origine. Le produit MUST NOT promettre qu'un tel message ne révèle rien : la capacité `controle-push` refuse ces commits au push, mais pas ceux créés hors passerelle.

#### Scenario: commit mixte fait hors passerelle (03)
- **GIVEN** un super-admin a fait directement sur GitHub un commit « révision salaires et ADR » qui modifie `rh/direction/grille-salaires.md` et `dev/choix-tech.md`
- **WHEN** bob lance `git log -p`
- **THEN** il voit le message « révision salaires et ADR », l'auteur, la date, et seulement le changement de `dev/choix-tech.md`

### Requirement: Vue servie cohérente avec le calcul des droits
La vue servie par une requête MUST être celle du commit de tête H de `main` lu par cette requête, qui a servi au calcul du filtre (capacité `resolution-droits`, exigence « Un seul état de référence par requête »). La passerelle SHALL la demander à josh-proxy par l'adresse épinglée sur H, `<dépôt>.git@<H en 40 caractères><filtre>.git`, qui sert la vue de H même si `main` a avancé (scénario 18). Elle MUST NOT servir une tête plus récente avec un filtre calculé sur une plus ancienne.

#### Scenario: vue épinglée sur la tête du calcul (18)
- **GIVEN** une requête de bob a lu la tête H1 et calculé le filtre de bob sur H1
- **WHEN** un commit H2 arrive sur `main` pendant cette requête, avant que la vue ne soit servie
- **THEN** bob reçoit la vue de H1, avec le même identifiant de tête qu'un clone fait quand `main` valait H1, et rien de H2

#### Scenario: droit retiré pendant un clone
- **GIVEN** la passerelle a calculé le filtre de carole sur la tête H1, où elle lit `rh/direction/`
- **WHEN** un commit H2 qui la retire de `rh-directors` arrive sur `main` avant que la vue ne lui soit servie
- **THEN** carole reçoit la vue de H1, ou un refus si sa demande d'objets arrive après que la passerelle a lu H2
- **AND** elle ne reçoit jamais le contenu de `rh/direction/` modifié après H1

### Requirement: Aucun objet obtenu par son identifiant
Une demande d'objet qui n'est pas la tête de la vue calculée par la requête (celle annoncée pour `main`) MUST être refusée, même si le demandeur connaît l'identifiant d'un objet caché.

#### Scenario: demande directe d'un objet caché (12)
- **GIVEN** bob connaît l'identifiant d'un ancien contenu de `rh/direction/grille-salaires.md` et celui d'un commit du dépôt amont
- **WHEN** il lance `git fetch origin <identifiant>` pour chacun
- **THEN** les deux demandes échouent (`not our ref` ou `unadvertised object`) et aucun objet n'est reçu

### Requirement: États des droits invalides dans l'historique
Pour la règle de visibilité, dans un état des droits invalide (refusé par la capacité `format-permissions`) qui n'est pas la tête, une identité SHALL lire un chemin si et seulement si elle le lit dans l'état valide précédent **et** dans l'état valide suivant ; sans état valide précédent, elle ne lit rien. Un état invalide n'interrompt donc pas un accès qui existe avant et après. Une tête invalide relève de la capacité `format-permissions`.

#### Scenario: faute corrigée sur GitHub
- **GIVEN** bob lit `dev/` depuis le premier commit ; un super-admin pousse sur GitHub un `dev/.permissions` invalide au commit X, puis le corrige au commit Y
- **WHEN** bob clone après Y
- **THEN** sa vue de `dev/` commence au premier commit et contient les commits X et Y, sans coupure

#### Scenario: historique ancien au format non pris en charge
- **GIVEN** les commits de `brain/` antérieurs à la migration contiennent `files:` et `push_mode: pr`
- **WHEN** la passerelle calcule les vues
- **THEN** ces états ne donnent aucun droit, et chaque vue commence au plus tôt au commit de migration
- **AND** `.org/` lui aussi n'apparaît qu'à partir du commit de migration

### Requirement: Avance rapide à l'octroi
Quand une identité reçoit un droit sur un chemin qu'elle ne lisait pas, un clone existant SHALL avancer en avance rapide : les commits déjà reçus gardent leurs identifiants et `git pull --ff-only` réussit, y compris après plusieurs octrois successifs.

#### Scenario: clone antérieur à l'octroi (06)
- **GIVEN** zoé a cloné avant de recevoir `read` sur `rh/direction/` au commit G
- **WHEN** elle lance `git pull --ff-only`
- **THEN** la commande réussit, l'ancienne tête de son clone devient le parent du commit G de sa vue, et son clone a la même tête qu'un clone neuf

### Requirement: Révocation
Quand un droit de lecture est retiré, y compris par la personne elle-même dans un push, le chemin MUST disparaître de la vue dans tout l'historique ; les commits antérieurs à son ancienne période d'accès gardent leurs identifiants. Un clone existant SHALL recevoir une mise à jour forcée de `origin/main` (`git pull --ff-only` y échoue) ; un clone neuf ne contient aucun objet du chemin retiré. Restreindre un dossier ouvert à `@all` réécrit donc l'historique chez chacun de ses lecteurs.

#### Scenario: carole quitte la direction RH (08)
- **GIVEN** carole a un clone qui contient `rh/direction/`
- **WHEN** etienne la retire de `rh-directors` puis carole lance `git fetch`
- **THEN** `git fetch` affiche `(forced update)` pour `origin/main` et `git pull --ff-only` échoue
- **AND** un clone neuf de carole ne contient aucun chemin sous `rh/direction/`

#### Scenario: dossier ouvert à tous restreint
- **GIVEN** `rh/` est lisible par `@all` et zoé en a un clone
- **WHEN** un admin de `rh/` y pose `inherit: false` puis zoé lance `git fetch`
- **THEN** `git fetch` affiche `(forced update)` pour `origin/main`, comme pour toute personne qui lisait `rh/`

### Requirement: Nouvel octroi après une révocation
Après un nouvel octroi, un clone fait pendant une période d'accès antérieure SHALL NOT pouvoir avancer en rapide, puisque cette période n'est plus montrée. La documentation MUST dire quoi faire : refaire un clone, ou remettre son clone à zéro (`git fetch` puis `git reset --hard origin/main`).

#### Scenario: clone d'une période antérieure après un nouvel octroi (13)
- **GIVEN** carole a cloné pendant une première période d'accès à `rh/direction/`, a été retirée, puis remise
- **WHEN** elle lance `git pull --ff-only`
- **THEN** la commande échoue (« Diverging branches »), et un clone neuf réussit

### Requirement: Limite de la révocation sur le poste client
Le produit MUST NOT prétendre effacer le contenu déjà reçu : après révocation, ce contenu reste sur le poste tant que la personne ne le purge pas elle-même, et le serveur ne peut ni l'y forcer ni le vérifier. La documentation SHALL donner la commande de purge.

#### Scenario: contenu encore présent après révocation (08)
- **GIVEN** carole vient de recevoir la mise à jour forcée
- **WHEN** elle cherche le texte de `grille-salaires.md` dans les objets de son clone
- **THEN** il est encore présent
- **AND** il n'est plus présent après `git reset --hard origin/main`, `git reflog expire --expire=now --all` et `git gc --prune=now`

### Requirement: Déplacement vers un dossier fermé
Le produit MUST NOT promettre qu'un fichier déplacé vers un dossier fermé cache ses anciennes versions : elles restent, à l'ancien chemin, dans la vue de ceux qui lisaient ce chemin. La documentation SHALL dire la conduite à tenir : considérer ce contenu comme connu des anciens lecteurs, et créer un contenu confidentiel directement dans un dossier fermé ; seule une réécriture de l'historique du dépôt amont, hors produit, retire les anciennes versions du serveur.

#### Scenario: grille déplacée dans rh/direction/
- **GIVEN** `rh/grille-salaires.md`, lisible par `@all`, est supprimé au commit M puis recréé sous `rh/direction/` au commit suivant (un déplacement en un seul commit est refusé au push, capacité `controle-push`, exigence « Mêmes lecteurs pour tous les chemins d'un commit »)
- **WHEN** julien clone
- **THEN** sa vue contient encore les versions de `rh/grille-salaires.md` antérieures à M, et rien de `rh/direction/`

### Requirement: Historique linéaire exigé pour la coupure
Si `main` contient un commit de fusion postérieur au plus ancien début de période utilisé par le filtre d'une identité, la passerelle MUST refuser la lecture à cette identité avec HTTP 503 et le message `historique non linéaire sur main : coupure dans le temps non sûre`, car une branche fusionnée peut alors montrer du contenu antérieur à l'octroi.

#### Scenario: branche fusionnée après un octroi (06)
- **GIVEN** une branche commencée avant l'octroi de `rh/direction/` à carole a été fusionnée sur GitHub après cet octroi
- **WHEN** carole lance `git fetch`
- **THEN** la passerelle répond HTTP 503 avec ce message et carole ne reçoit aucun objet
- **AND** bob, dont la vue n'a pas de coupure après la fusion, lit normalement

### Requirement: Identifiants de commit stables
Pour un même état du dépôt amont, la vue d'une identité SHALL avoir les mêmes identifiants de commit à chaque opération, quelle que soit l'instance du conteneur et y compris après un redémarrage à vide.

#### Scenario: redémarrage du conteneur (09)
- **GIVEN** bob a cloné, puis le conteneur a été arrêté et relancé sans aucune donnée
- **WHEN** bob lance `git fetch`
- **THEN** la commande ne reçoit aucun commit et `origin/main` garde le même identifiant

### Requirement: Vue vide
Si une identité authentifiée n'a aucun chemin visible à la tête, la passerelle MUST répondre HTTP 403 avec le message `aucun droit de lecture sur ce dépôt`, sans interroger josh-proxy (qui servirait un dépôt vide).

#### Scenario: agent sans droit
- **GIVEN** `agent-ci` est déclaré dans `.org/agents.yaml` mais cité dans aucun `grants`
- **WHEN** il lance `git clone`
- **THEN** la passerelle répond HTTP 403 avec ce message

### Requirement: Vue impossible à calculer ou à servir
Si la vue d'une identité ne peut pas être calculée ou servie pour une raison technique (filtre trop long pour josh-proxy, erreur ou délai dépassé de josh), la passerelle MUST répondre HTTP 503 à cette seule identité avec le message `vue indisponible : prévenez un super-admin`, sans rien servir, et MUST NOT servir une vue plus large ni un autre filtre. Le journal SHALL donner la cause, le nombre de dossiers à droits propres et de périodes, la longueur du filtre, sans filtre ni chemin.

#### Scenario: filtre refusé par josh
- **GIVEN** le filtre de zoé, qui a reçu des droits sur de nombreux dossiers dans des commits différents, est refusé par josh-proxy parce que trop long
- **WHEN** elle clone
- **THEN** la passerelle répond HTTP 503 avec ce message et zoé ne reçoit aucun objet
- **AND** les autres identités lisent normalement
- **AND** le journal indique la cause, les deux nombres et la longueur du filtre, sans le filtre ni aucun chemin

#### Scenario: aucun repli vers une vue plus large
- **GIVEN** josh-proxy échoue à calculer la vue coupée dans le temps de carole
- **WHEN** carole lance `git fetch`
- **THEN** la passerelle répond HTTP 503 et ne réessaie pas avec un filtre sans coupure ni avec le filtre d'une autre identité

#### Scenario: aucun plafond fixe de périodes ni de dossiers
- **GIVEN** zoé a reçu, un par un, des droits sur 51 dossiers dans 51 commits différents, et josh-proxy accepte son filtre
- **WHEN** elle clone
- **THEN** elle reçoit sa vue normalement
