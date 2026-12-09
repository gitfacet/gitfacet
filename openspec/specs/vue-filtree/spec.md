# vue-filtree — spécification

> **Spécification canonique** (source de vérité). Issue de `openspec/changes/mvp-phase-1/specs/vue-filtree/spec.md`, consolidée le 9 décembre 2026 avec les décisions de [`docs/adr/`](../../../docs/adr/README.md) et les scénarios de [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md). État d'implémentation : lecture filtrée en place dans `server/` (deux passes sur la même tête, `main` seule, coupure dans le temps) ; scénarios `L01`–`L14`, `X13`, `X14`.

## Purpose

Définir ce qu'une identité reçoit quand elle lit le dépôt avec `git clone`, `git fetch` ou `git pull` à travers la passerelle : quelles références, quels fichiers, quels commits, quels objets, depuis quand, et ce qui se passe quand un droit est accordé ou retiré. Dire aussi ce que le produit ne peut pas garantir sur le poste de la personne.

Termes : un « déplacement » est, dans un commit de `main`, un fichier dont le chemin change sans que son contenu change (renommage exact, `git mv` sans modification) ; un dossier déplacé compte comme un déplacement par fichier. Un « objet » Git est un élément stocké dans un dépôt (contenu de fichier, liste d'un dossier, commit) ; son « identifiant » est une empreinte de 40 caractères calculée sur son contenu. La « vue » d'une identité est le dépôt filtré qu'elle reçoit ; ses commits ont des identifiants propres à la vue. josh-proxy est le logiciel placé derrière la passerelle qui calcule les vues ; un « filtre » est l'expression qui lui dit quoi garder. L'« état des droits » d'un commit est le contenu de ses fichiers de droits (`.org/` et les `.permissions`) ; les états des droits de `main` se lisent en suivant le premier parent de chaque commit, de la racine de l'historique jusqu'à la tête. Un « dossier à droits propres » est un dossier qui porte un `.permissions` dans au moins un état des droits de cet historique, même s'il n'en porte plus à la tête. Une « période » du filtre d'une identité commence à chaque commit où un nouveau chemin devient visible pour elle. Un « dossier fermé » est un dossier dont le `.permissions` contient `inherit: false`. « Avance rapide » (fast-forward) : la nouvelle version prolonge l'historique déjà reçu sans le réécrire. « Mise à jour forcée » (forced update) : l'historique reçu est remplacé. Une « opération Git » est un `clone`, `fetch` ou `push` complet (capacité `resolution-droits`). Codes HTTP cités : 403 interdit, 404 introuvable, 503 service indisponible.

Les numéros entre parenthèses renvoient à `tests/phase0/scenarios/NN-…`. Jeu de référence : celui de `tests/e2e/SCENARIOS.md`, section 2 (super-admins `antoine` et `etienne` ; `@all` intégré ; groupes `dev`, `rh`, `rh-directors`, `managers` ; dossiers `company-brain/`, `dev/`, `rh/`, `rh/direction/` fermé, `rh/archives/confidentiel/` fermé, `users/<nom>/`, `juridique/`), décrit aussi dans la capacité `resolution-droits`. Adresse du dépôt dans les exemples : `https://git.acme.test/company-brain.git`.

## Requirements

### Requirement: Adresse unique du dépôt
La passerelle SHALL servir le dépôt à la seule adresse `/<dépôt>.git`, où `<dépôt>` est la valeur de `GITACL_REPO` (par exemple `/acme/company-brain.git`). Toute adresse qui commence par `/<dépôt>.git` sans être l'une des trois adresses Git de l'exigence « Adresses servies » (capacité `image-deployable`), y compris une syntaxe de filtre josh (`:/`, `::`, `:[`) et Git LFS (`/<dépôt>.git/info/lfs/…`), MUST recevoir HTTP 404 après authentification (HTTP 401 sans jeton valide).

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
Un chemin SHALL être visible dans un commit de la vue d'une identité si et seulement si elle a le droit de le lire (rôle au moins `read`) dans l'état des droits de ce commit **et** dans tous les états des droits suivants jusqu'à la tête, **et** s'il n'est pas masqué comme ancien chemin d'un fichier déplacé (exigence « Fichier déplacé vers un chemin invisible »). La passerelle MUST tenir compte de tous les dossiers à droits propres de l'historique, pas seulement de ceux de la tête.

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
La vue SHALL contenir les chemins visibles selon la règle de visibilité, à leurs vrais chemins, plus `.org/` si l'identité lit la racine `/` (capacité `resolution-droits`), dans chaque commit à partir du premier état des droits valide de l'historique (capacité `resolution-droits`). Elle MUST NOT contenir d'objet d'un chemin non visible : ni contenu, ni nom de fichier ou de dossier, ni message d'un commit qui ne touche que des chemins non visibles.

#### Scenario: vue de claire (01, 02)
- **WHEN** claire clone
- **THEN** son clone contient `/.permissions`, `.org/…`, `company-brain/…`, `dev/…`, `rh/.permissions` et `rh/politique-rh.md`
- **AND** la liste de tous les objets de son clone (`git rev-list --all --objects`) ne contient aucun chemin sous `rh/direction/`, et aucun objet local ne contient le texte de `grille-salaires.md`

#### Scenario: commit entièrement caché (03)
- **GIVEN** carole a fait un commit qui ne modifie que `rh/direction/grille-salaires.md`
- **WHEN** bob lance `git log`
- **THEN** ce commit et son message n'apparaissent pas

### Requirement: Commit mixte visible en entier
Un commit qui modifie au moins un chemin visible SHALL apparaître, réduit à ses changements visibles, avec son message, son auteur et sa date d'origine. Le produit MUST NOT promettre qu'un tel message ne révèle rien : `controle-push` ne compare que les lecteurs du moment, donc un commit accepté devient mixte après une restriction ou un déplacement ultérieur ; hors passerelle, la règle de branche empêche d'en créer, sauf levée par un administrateur du dépôt.

#### Scenario: commit mixte fait hors passerelle, cas résiduel (03)
- **GIVEN** un administrateur du dépôt GitHub a levé la règle de branche de `main`, puis un super-admin a fait directement sur GitHub un commit « révision salaires et ADR » qui modifie `rh/direction/grille-salaires.md` et `dev/choix-tech.md`
- **WHEN** bob lance `git log -p`
- **THEN** il voit le message « révision salaires et ADR », l'auteur, la date, et seulement le changement de `dev/choix-tech.md`

#### Scenario: commit accepté devenu mixte après un déplacement (21)
- **GIVEN** un commit « secret v3 et autre », accepté au push parce que `dev/secret.md` et `dev/autre.md` avaient les mêmes lecteurs, puis le déplacement de `dev/secret.md` vers `rh/direction/` au commit C
- **WHEN** bob, qui ne lit pas `rh/direction/`, lance `git log -p`
- **THEN** il voit ce commit avec son message « secret v3 et autre », réduit au changement de `dev/autre.md`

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
Pour la règle de visibilité, dans un état des droits invalide (refusé par la capacité `format-permissions`) qui n'est pas la tête, une identité SHALL lire un chemin si et seulement si elle le lit dans l'état valide précédent **et** dans l'état valide suivant ; sans état valide précédent, elle ne lit rien. C'est une défense de second rang : un tel état ne peut naître que hors passerelle, si la règle de branche du dépôt amont est levée. Une tête invalide relève de la capacité `format-permissions`.

#### Scenario: faute corrigée sur GitHub pendant une levée de la règle
- **GIVEN** bob lit `dev/` depuis le premier commit ; un administrateur du dépôt GitHub lève la règle de branche, un super-admin pousse sur GitHub un `dev/.permissions` invalide au commit X, puis le corrige au commit Y
- **WHEN** bob clone après Y
- **THEN** sa vue de `dev/` commence au premier commit et contient les commits X et Y, sans coupure

#### Scenario: historique ancien au format non pris en charge
- **GIVEN** des commits anciens d'un dépôt contiennent des fichiers de droits illisibles (YAML cassé, clé inconnue)
- **WHEN** la passerelle calcule les vues
- **THEN** ces états ne donnent aucun droit, et chaque vue commence au plus tôt au premier état valide
- **AND** `.org/` lui aussi n'apparaît qu'à partir de cet état
- **AND** un état au format historique v2 (`files:`, `push_mode`, `history_on_grant`, `owners`) n'est pas invalide en lecture : il relève de la compatibilité en lecture (capacité `format-permissions`)

#### Scenario: dépôt déjà utilisé mis en service
- **GIVEN** un dépôt existant de 300 commits, sans aucun fichier de droits, reçoit au commit M le commit de migration qui ajoute `.org/` et les `.permissions`
- **WHEN** bob clone à travers la passerelle
- **THEN** sa vue commence au commit M : aucun des 300 commits antérieurs, ni leurs messages, n'y figure

#### Scenario: dépôt déjà utilisé avec renommage et fusion avant la migration
- **GIVEN** un dépôt existant dont l'historique antérieur au commit de migration M contient un renommage exact de `dev/a.md` vers `rh/a.md`, puis un commit de fusion
- **WHEN** bob, qui lit `dev/` mais pas `rh/` à partir de M, clone à travers la passerelle
- **THEN** le renommage n'est pas retenu (aucun droit avant M), son filtre n'a aucune borne antérieure à M, et sa vue est servie sans refus 503
- **AND** sa vue commence au commit M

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

#### Scenario: volume reçu quand le dossier restreint existait depuis le début (22)
- **GIVEN** un dépôt de 47 Mio (environ 50 Mo) et 250 commits dont un dossier présent depuis le premier commit porte environ 10 % du contenu, et une copie existante de la vue complète
- **WHEN** ce dossier devient caché pour la personne puis elle lance `git fetch`
- **THEN** tous les commits de sa vue changent d'identifiant et elle reçoit à peu près autant qu'un clone neuf de sa nouvelle vue (43 Mio, environ 45 Mo), faute de commit commun avec l'ancienne copie

### Requirement: Réalignement d'une copie après une réécriture
La documentation SHALL donner, pour une copie dont l'historique a été réécrit (révocation, restriction d'un dossier, fichier déplacé vers un chemin invisible), les commandes qui la réalignent sans perdre le travail local : sans commit local, `git fetch` puis `git reset --hard origin/main` ; avec des commits locaux sur des fichiers restés visibles, `git pull --rebase` ; sinon, la suite `git format-patch` puis `git apply --exclude`. Elle MUST aussi donner la commande de nettoyage du disque.

#### Scenario: copie sans commit local (22)
- **GIVEN** zoé n'a aucun commit local et sa vue vient d'être réécrite
- **WHEN** elle lance `git fetch` puis `git reset --hard origin/main`
- **THEN** sa copie est alignée sur sa nouvelle vue, sans fichier modifié

#### Scenario: commit local sur un fichier resté visible (22)
- **GIVEN** zoé a un commit local non envoyé qui modifie `company-brain/SKILL.md`, resté visible, et sa vue vient d'être réécrite
- **WHEN** elle lance `git pull --rebase` puis `git push`
- **THEN** son commit est rejoué sur la nouvelle vue et le push est accepté
- **AND** avec le réglage `pull.rebase true`, recommandé aux postes durables, `git pull` sans option réussit de la même façon
- **AND** sans ce réglage, `git pull` sans option échoue (« Need to specify how to reconcile divergent branches »), et `git pull --no-rebase` échoue toujours (« refusing to merge unrelated histories ») : la documentation le dit

#### Scenario: commit local qui touche le dossier devenu caché (22)
- **GIVEN** zoé a un commit local qui modifie `petit/f1.bin`, devenu caché, et `notes/zoe.md`, resté visible
- **WHEN** elle lance `git pull --rebase`
- **THEN** le rebase s'arrête sur un conflit modification/suppression de `petit/f1.bin`
- **AND** la suite documentée réussit : `git rebase --abort`, `git format-patch --binary -1 -o <dossier>`, `git reset --hard origin/main`, `git apply --index --exclude='petit/*' <fichier>`, commit et push, qui n'écrit que `notes/zoe.md`

#### Scenario: nettoyage du disque après réécriture (22)
- **GIVEN** la copie de zoé, alignée par `git reset --hard origin/main`, occupe encore 91 Mio (environ 95 Mo) dont l'ancien contenu
- **WHEN** elle lance `git reflog expire --expire=now --all && git gc --prune=now`
- **THEN** la copie ne contient plus d'objet de l'ancien contenu et occupe à peu près la taille de sa nouvelle vue (43 Mio, environ 45 Mo)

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

### Requirement: Fichier déplacé vers un chemin invisible
Un déplacement de P vers Q au commit C de `main` (renommage exact) est retenu pour une identité si Q n'est pas visible au commit C dans sa vue et si P lui serait visible, par la seule règle des droits, dans au moins une période antérieure à C. Alors P MUST NOT être visible dans aucun commit antérieur à C de sa vue. Un déplacement non retenu SHALL n'ajouter ni borne ni chemin exclu. La règle s'applique fichier par fichier et en chaîne.

#### Scenario: déplacement simple vers un dossier fermé (21)
- **GIVEN** `dev/secret.md` a eu trois versions, puis le commit C le déplace par `git mv` vers `rh/direction/secret.md` sans le modifier ; bob lit tout sauf `rh/direction/`
- **WHEN** bob clone
- **THEN** aucun objet de son clone ne contient une version de `dev/secret.md`, et `dev/secret.md` n'apparaît dans aucun commit de sa vue
- **AND** le commit C et les commits qui ne modifiaient que `dev/secret.md` sont absents de sa vue, messages compris
- **AND** un commit qui modifiait aussi `dev/autre.md` reste, avec son message d'origine, réduit au changement de `dev/autre.md`

#### Scenario: déplacement poussé à travers une vue (21)
- **GIVEN** bob lit tout sauf `rh/private/` et lance `git mv dev/autre.md rh/direction/autre.md`, sans autre changement
- **WHEN** il pousse ce commit
- **THEN** le push est accepté et le dépôt amont reçoit un seul commit, un renommage exact de `dev/autre.md` vers `rh/direction/autre.md`, que la commande de détection retrouve
- **AND** `rh/private/` est intact et l'historique amont ne diverge pas

#### Scenario: lectrice de la destination (21)
- **GIVEN** le même déplacement ; carole lit `dev/` et `rh/direction/`
- **WHEN** carole lance `git log --follow -- rh/direction/secret.md`
- **THEN** elle voit tout l'historique du fichier, versions antérieures à C comprises

#### Scenario: fichier recréé plus tard à l'ancien chemin (21)
- **GIVEN** après le déplacement C, un commit R crée un nouveau fichier `dev/secret.md`, sans rapport avec l'ancien
- **WHEN** bob clone
- **THEN** il voit ce nouveau fichier à partir de R, et c'est le seul contenu nommé `dev/secret.md` dans tout son clone

#### Scenario: masquage par excès d'un fichier homonyme antérieur
- **GIVEN** un fichier `dev/secret.md` sans rapport a existé puis a été supprimé bien avant qu'un autre fichier, créé plus tard au même chemin, soit déplacé vers `rh/direction/` au commit C
- **WHEN** bob clone
- **THEN** aucun des deux fichiers n'apparaît dans les commits antérieurs à C de sa vue

#### Scenario: déplacements en chaîne
- **GIVEN** le commit C1 déplace `dev/plan.md` vers `rh/plan.md`, lisible par bob, puis le commit C2 déplace `rh/plan.md` vers `rh/direction/plan.md`
- **WHEN** bob clone
- **THEN** ni `dev/plan.md` ni `rh/plan.md` n'apparaissent dans aucun commit de sa vue antérieur à C2

#### Scenario: dossier déplacé, fichier par fichier (21)
- **GIVEN** `dev/projet-x/` contenait `x1.md`, `sous/x2.md` et `ancien.md` ; `ancien.md` a été supprimé, puis le commit C déplace le dossier vers `rh/direction/projet-x/`
- **WHEN** la passerelle calcule le filtre de bob à partir de la sortie de la commande de détection, puis bob clone
- **THEN** le filtre exclut `dev/projet-x/x1.md` et `dev/projet-x/sous/x2.md` un par un, sans exclure le dossier entier
- **AND** aucune version de ces deux fichiers n'apparaît dans sa vue
- **AND** les versions de `dev/projet-x/ancien.md`, qui n'a pas été déplacé, restent visibles avant sa suppression, comme pour tout fichier supprimé

#### Scenario: dossier d'arrivée fermé après le déplacement
- **GIVEN** le commit C déplace `dev/note.md` vers `rh/comite/note.md`, que bob lit alors ; plus tard, le commit F ferme `rh/comite/` à bob
- **WHEN** bob clone après F
- **THEN** ni `rh/comite/note.md` ni `dev/note.md` n'apparaissent dans aucun commit de sa vue antérieur à F

#### Scenario: déplacement combiné à un autre octroi (21)
- **GIVEN** le déplacement C de `dev/secret.md` vers `rh/direction/`, et l'octroi de `rh/private/` à bob au commit G, avant ou après C
- **WHEN** bob clone
- **THEN** sa vue ne contient ni version de `dev/secret.md` antérieure à C, ni contenu de `rh/private/` antérieur à G
- **AND** les bornes C et G sont écrites dans l'ordre de l'historique, chaque période cumulant ses restrictions

#### Scenario: deux fichiers déplacés à deux commits (21)
- **GIVEN** `dev/a.md` est déplacé vers `rh/direction/` au commit Ca, puis `dev/b.md` au commit Cb
- **WHEN** bob clone
- **THEN** sa vue ne contient aucune version de `dev/a.md` antérieure à Ca, ni de `dev/b.md` antérieure à Cb

#### Scenario: réorganisation interne à un dossier non lu (21)
- **GIVEN** bob ne lit pas `rh/direction/`, et le commit CI renomme `rh/direction/a.md` en `rh/direction/archives-a.md`
- **WHEN** la passerelle calcule le filtre de bob
- **THEN** ce déplacement n'est pas retenu : le filtre n'a ni borne en CI ni exclusion de `rh/direction/a.md`
- **AND** un filtre qui les contiendrait donnerait le même identifiant de tête : la vue de bob est inchangée

#### Scenario: copie existante faite avant le déplacement (21)
- **GIVEN** bob a cloné avant le commit C
- **WHEN** il lance `git fetch` après C
- **THEN** `git fetch` affiche `(forced update)` : son historique est réécrit à partir du premier commit qui touchait `dev/secret.md`
- **AND** les anciennes versions restent dans sa copie jusqu'à `git reset --hard origin/main`, `git reflog expire --expire=now --all` et `git gc --prune=now`, après quoi elles n'y sont plus

### Requirement: Déplacement non détecté
Seul un renommage exact est un déplacement au sens de l'exigence « Fichier déplacé vers un chemin invisible ». Un renommage avec modification dans le même commit, une suppression puis un ajout du même contenu en deux commits, ou une copie puis la suppression de l'original SHALL être traités comme une suppression et une création : l'ancien chemin garde son historique visible. La documentation MUST donner le geste sûr : renommer seul (`git mv`), puis modifier dans un commit suivant.

#### Scenario: suppression puis ajout en deux commits (21)
- **GIVEN** `rh/notes-direction.md`, lisible par `@all`, est supprimé au commit M, puis le même contenu est ajouté sous `rh/direction/notes.md` au commit suivant
- **WHEN** julien clone
- **THEN** sa vue contient encore les versions de `rh/notes-direction.md` antérieures à M, et rien de `rh/direction/`

#### Scenario: copie puis suppression de l'original (21)
- **GIVEN** `rh/notes-direction.md` est copié sous `rh/direction/notes.md` au commit K, puis supprimé au commit suivant
- **WHEN** julien clone
- **THEN** sa vue contient encore les versions de `rh/notes-direction.md` antérieures à sa suppression

### Requirement: Historique linéaire exigé pour la coupure
Si `main` contient un commit de fusion postérieur à la plus ancienne borne du filtre d'une identité (début de période ou déplacement retenu), la passerelle MUST refuser la lecture à cette identité avec HTTP 503 et le message `historique non linéaire sur main : coupure dans le temps non sûre`, car une branche fusionnée peut alors montrer du contenu antérieur à la borne : le filtre ne suit que les ancêtres de chaque borne.

#### Scenario: branche fusionnée après un octroi (06)
- **GIVEN** pendant une levée de la règle de branche (cas résiduel), une branche commencée avant l'octroi de `rh/direction/` à carole a été fusionnée sur GitHub après cet octroi
- **WHEN** carole lance `git fetch`
- **THEN** la passerelle répond HTTP 503 avec ce message et carole ne reçoit aucun objet
- **AND** bob, dont la vue n'a pas de coupure après la fusion, lit normalement

#### Scenario: fusion antérieure au commit de migration
- **GIVEN** un dépôt déjà utilisé dont l'historique contient un commit de fusion antérieur au commit de migration M
- **WHEN** bob clone
- **THEN** la plus ancienne borne de son filtre est au plus tôt M, la fusion ne lui est pas postérieure, et la lecture est servie

### Requirement: Identifiants de commit stables
Pour un même état du dépôt amont, la vue d'une identité SHALL avoir les mêmes identifiants de commit à chaque opération, quelle que soit l'instance du conteneur et y compris après un redémarrage à vide.

#### Scenario: redémarrage du conteneur (09)
- **GIVEN** bob a cloné, puis le conteneur a été arrêté et relancé sans aucune donnée
- **WHEN** bob lance `git fetch`
- **THEN** la commande ne reçoit aucun commit et `origin/main` garde le même identifiant

### Requirement: Vue vide
Si une identité authentifiée n'a aucun chemin visible à la tête, la passerelle MUST répondre HTTP 403 avec le message `aucun droit de lecture sur ce dépôt`, sans interroger josh-proxy (qui servirait un dépôt vide). `.org/` MUST NOT être servi seul : il ne compte pas comme chemin visible pour cette règle.

#### Scenario: identité sans aucun droit (L03)
- **GIVEN** la variante sans `@all` à la racine de `tests/e2e/SCENARIOS.md` (`/.permissions` avec `grants: {}`)
- **WHEN** `fantome`, authentifié et membre d'aucun groupe, lance `git clone`
- **THEN** la passerelle répond HTTP 403 avec ce message
- **AND** aucun dépôt vide n'est servi et `.org/` n'est pas exposé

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
