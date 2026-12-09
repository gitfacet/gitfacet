# controle-push — spécification

> **Spécification canonique** (source de vérité). Issue de `openspec/changes/mvp-phase-1/specs/controle-push/spec.md`, consolidée le 9 décembre 2026 avec les décisions de [`docs/adr/`](../../../docs/adr/README.md) et les scénarios de [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md). État d'implémentation : **non construit** (la passerelle répond encore `403` à tout push) ; scénarios cibles `A01`–`A16`, `S01`–`S11`, `M01`–`M14`, `C01`–`C12`, `X01`–`X15`.

## Purpose

Définir les contrôles que la passerelle git-acl applique à un `git push` avant toute écriture dans le dépôt amont, le format des refus, et ce que ces contrôles ne couvrent pas. josh-proxy (le logiciel placé derrière la passerelle qui calcule les vues) ne contrôle rien avant d'écrire, ignore en silence une écriture hors de la vue (`tests/phase0/scenarios/05-…`), accepte des pushs vers d'autres branches (16), peut écraser un dossier caché (17), exécute les options de push du client (18) et peut écrire un push qu'il déclare en échec (19) : la passerelle reçoit donc le push elle-même, le contrôle entièrement, puis seulement le transmet à josh. Les numéros entre parenthèses renvoient aux scénarios `tests/phase0/scenarios/NN-…`, qui prouvent le comportement de josh seul.

Termes : le « paquet » d'un push est l'ensemble compressé des objets que `git` envoie. Le « dépôt amont » est le dépôt GitHub qui fait foi. Le « commit de base » est la tête de `main` du dépôt amont lue au début de la requête HTTP qui reçoit le push (un `git push` fait deux requêtes : l'annonce des références, puis l'envoi des commits) ; tous les rôles du push y sont calculés (capacité `resolution-droits`). Un « chemin modifié » est un fichier ajouté, modifié ou supprimé par un commit par rapport à son parent ; un renommage compte comme une suppression plus un ajout, sauf pour l'exigence « Commit fait uniquement de déplacements ». Un « renommage exact » est un fichier dont le chemin change sans que son contenu change dans le même commit (`git mv` sans modification). « Avance rapide » : le nouveau commit prolonge la tête actuelle sans la réécrire. Un « commit de fusion » a plusieurs parents. Un « lien symbolique » est un fichier qui pointe vers un autre chemin ; un « sous-module » est un dépôt Git inclus dans un autre. Deux noms « ne diffèrent que par la casse » quand seules les majuscules et minuscules changent (`Direction` et `direction`) ; ils « ne diffèrent que par la forme Unicode » quand un même caractère accentué est encodé de deux façons (`é` en un seul caractère, ou `e` suivi d'un accent). Sur un poste qui ne distingue pas la casse (macOS et Windows par défaut) ou qui unifie les encodages, ces deux noms désignent le même fichier.

Unités de taille, celles de la documentation de GitHub : 1 Mio (mébioctet) = 1 048 576 octets ; 1 Gio (gibioctet) = 1 024 Mio = 1 073 741 824 octets. Les limites de taille du contenu du dépôt sont celles de GitHub, ni plus strictes ni plus larges (décision D26 de `design.md`) ; seule limite propre, 64 Kio par fichier de droits (capacité `format-permissions`, D27).

Format de refus, une ligne par motif, au plus 20 lignes puis `… et N autres` : `remote: git-acl: refusé : <chemin> : <code> : <explication>`. Pour les codes `branche` et `push-trop-gros`, `<chemin>` est le nom de la référence poussée. Les codes sont `branche`, `avance-rapide`, `fusion`, `non-autorise`, `format`, `lecteurs-differents`, `fichier-trop-gros`, `push-trop-gros`, `amont`. Jeu de référence : celui de `tests/e2e/SCENARIOS.md`, section 2 (super-admins `antoine` et `etienne` ; `@all` intégré ; groupes `dev`, `rh`, `rh-directors`, `managers` ; dossiers `company-brain/`, `dev/`, `rh/`, `rh/direction/` fermé, `rh/archives/confidentiel/` fermé, `users/<nom>/`, `juridique/`), décrit aussi dans la capacité `resolution-droits`.

## Requirements

### Requirement: Contrôle avant écriture
La passerelle SHALL recevoir le push dans un dépôt temporaire, appliquer tous les contrôles de cette capacité à chaque nouveau commit, puis seulement écrire les commits dans le dépôt amont. Aucune écriture dans le dépôt amont MUST avoir lieu avant la fin des contrôles. Le résultat affiché par `git push` SHALL être celui de l'écriture dans le dépôt amont (exigence « Résultat du push relu dans le dépôt amont »).

#### Scenario: push accepté (04)
- **GIVEN** bob a cloné et modifie `dev/choix-tech.md` puis `dev/notes.md` dans deux commits
- **WHEN** il lance `git push origin main`
- **THEN** `git push` réussit, le dépôt amont avance de deux commits sur le commit de base, seuls ces deux fichiers changent
- **AND** le message, l'auteur et la date de chaque commit sont conservés

#### Scenario: aucune divergence après un push accepté (04, 07)
- **GIVEN** le push de bob vient d'être accepté
- **WHEN** bob lance `git fetch`
- **THEN** `origin/main` est égal à son commit local, et un clone neuf de bob a la même tête

### Requirement: Dépôt temporaire isolé
Le dépôt temporaire qui reçoit un push MUST être créé pour ce seul push, dans un dossier qui lui est propre, accessible au seul processus de la passerelle, et supprimé à la fin quel que soit le résultat (accepté, refusé, erreur, connexion coupée). Aucun objet MUST être partagé entre les dépôts temporaires de deux pushs de personnes différentes, même simultanés.

#### Scenario: dossier supprimé après un refus
- **WHEN** le push de bob est refusé avec le code `non-autorise`
- **THEN** le dossier temporaire de ce push n'existe plus

#### Scenario: deux pushs simultanés de personnes différentes
- **GIVEN** carole et bob poussent en même temps sur la même instance
- **WHEN** on inspecte le dépôt temporaire du push de bob pendant son contrôle
- **THEN** il ne contient aucun objet de `rh/direction/`, même par un renvoi vers un autre dépôt

### Requirement: Options de push refusées
La passerelle MUST NOT annoncer au client la prise en charge des options de push (`git push -o …`), et un push qui en porte MUST être refusé entier, sans rien écrire dans le dépôt amont. Elle MUST NOT transmettre d'option de push à josh-proxy, qui en exécute certaines : `-o force` y force l'écriture et efface des commits cachés, `-o base=…` y crée une branche (scénarios 16 et 18).

#### Scenario: push forcé par une option (18)
- **GIVEN** un commit caché a été ajouté sur `main` après le dernier `git pull` de bob
- **WHEN** bob lance `git push -o force origin main` avec un commit autorisé
- **THEN** `git push` échoue (`the receiving end does not support push options`) sans rien envoyer
- **AND** le dépôt amont n'a pas changé et le commit caché reste dans l'historique de `main`

#### Scenario: client qui envoie des options sans annonce
- **WHEN** un client modifié envoie la liste d'options `force` alors que la passerelle ne l'a pas annoncée
- **THEN** la passerelle met fin au push sans rien écrire, et josh-proxy ne reçoit aucune option

### Requirement: Écriture sur la tête contrôlée
Le premier commit écrit MUST avoir pour parent le commit de base H des contrôles. La passerelle SHALL transmettre l'écriture à josh-proxy, vers `refs/heads/main` seule, par l'adresse épinglée sur H (`<dépôt>.git@<H><filtre>.git`), que josh refuse si `main` a bougé (scénario 18). Si `main` a changé, rien MUST être écrit et le push est refusé avec le code `amont` et l'explication `main a changé pendant le push : faites git pull --rebase puis poussez à nouveau`, sans relance.

#### Scenario: tête amont inchangée (18)
- **GIVEN** les contrôles du push de carole sur `rh/politique-rh.md` ont lu la tête H
- **WHEN** la passerelle écrit par l'adresse épinglée sur H et `main` vaut encore H
- **THEN** le push est accepté et le commit écrit a H pour parent

#### Scenario: tête amont avancée d'un commit caché pendant le push (18)
- **GIVEN** les contrôles du push de carole ont lu la tête H, puis un commit sur `rh/direction/`, caché pour elle, devient la tête
- **WHEN** la passerelle écrit par l'adresse épinglée sur H
- **THEN** josh refuse, le push est refusé avec le code `amont`, et le dépôt amont garde le commit caché pour tête

#### Scenario: deux pushs simultanés
- **GIVEN** bob pousse sur `dev/` ; ses contrôles ont lu la tête H1
- **WHEN** le push d'alice est écrit dans le dépôt amont (nouvelle tête H2) avant que celui de bob ne soit écrit
- **THEN** `git push` de bob échoue avec le code `amont` et rien de son push n'est écrit
- **AND** son prochain `git pull --rebase` puis `git push` réussit

#### Scenario: droit retiré pendant un push
- **GIVEN** les contrôles du push de claire sur `rh/notes.md` ont lu la tête H1, où elle a `write` sur `rh/`
- **WHEN** un commit qui lui retire ce droit devient la tête avant l'écriture
- **THEN** le push est refusé avec le code `amont` et rien n'est écrit

### Requirement: Tout ou rien
Si un seul contrôle échoue sur un seul commit du push, la passerelle MUST refuser le push entier et n'écrire aucun commit dans le dépôt amont. Le refus SHALL lister tous les motifs trouvés, dans le format de cette capacité, selon l'exigence « Un seul motif par chemin ».

#### Scenario: un commit fautif parmi trois
- **GIVEN** claire pousse trois commits ; seul le deuxième modifie `dev/choix-tech.md`, où elle n'a que `read`
- **WHEN** elle lance `git push`
- **THEN** le push est refusé avec `remote: git-acl: refusé : dev/choix-tech.md : non-autorise : écriture non autorisée sur ce chemin`
- **AND** le dépôt amont n'a reçu aucun des trois commits

### Requirement: Un seul motif par chemin
Pour chaque chemin poussé, la passerelle SHALL signaler au plus un motif : le premier qui s'applique dans cet ordre, `non-autorise` (exigences « Droits requis pour écrire », « Chemins proches… » et « Variantes de casse… »), puis `format` pour un nom réservé (capacité `format-permissions`), puis les autres contrôles. Le contrôle des mêmes lecteurs MUST n'être effectué, et son motif renvoyé, que si le push ne comporte aucun refus `non-autorise`.

#### Scenario: variante de casse de .permissions dans un dossier inscriptible
- **GIVEN** `dev/.permissions` existe et alice est `admin` sur `dev/`
- **WHEN** alice pousse `dev/.Permissions`
- **THEN** le push est refusé avec une seule ligne : `remote: git-acl: refusé : dev/.Permissions : format : nom réservé, seul .permissions (en minuscules) est accepté`

#### Scenario: variante de casse de .permissions dans un dossier caché
- **WHEN** claire, qui ne voit pas `rh/direction/`, pousse `rh/direction/.Permissions`
- **THEN** le push est refusé avec une seule ligne, de code `non-autorise`

### Requirement: Branche main seule
Le push SHALL pouvoir seulement mettre à jour `refs/heads/main`. Mettre à jour, créer ou supprimer une autre branche, pousser une étiquette, ou supprimer `main` MUST être refusé par la passerelle avec le code `branche`, sans rien transmettre à josh-proxy : josh accepte un push vers une autre branche existante, même par une adresse limitée à `main` (scénario 16).

#### Scenario: nouvelle branche refusée
- **WHEN** alice lance `git push origin HEAD:refs/heads/essai`
- **THEN** le push est refusé avec `remote: git-acl: refusé : refs/heads/essai : branche : seule la branche main est acceptée au MVP`

#### Scenario: branche existante du dépôt amont (16)
- **GIVEN** le dépôt amont contient une branche `brouillon`, que la passerelle n'annonce pas
- **WHEN** bob lance `git push origin HEAD:refs/heads/brouillon`
- **THEN** le push est refusé avec le code `branche` et la branche `brouillon` du dépôt amont est inchangée

#### Scenario: étiquette refusée
- **WHEN** bob lance `git push origin v2`
- **THEN** le push est refusé avec le code `branche`

### Requirement: Avance rapide uniquement
Le nouveau commit de tête MUST descendre de la tête de `main` dans la vue de la personne au commit de base ; sinon le push est refusé avec le code `avance-rapide` et l'explication `faites git pull --rebase puis poussez à nouveau`. Un push forcé (`--force`) MUST être refusé de la même façon.

#### Scenario: vue en retard
- **GIVEN** alice a poussé un changement de `dev/choix-tech.md` après le dernier `git pull` de bob
- **WHEN** bob pousse un commit fait sur l'ancienne tête
- **THEN** le push est refusé avec le code `avance-rapide`

#### Scenario: commit invisible arrivé entre-temps (04)
- **GIVEN** carole a poussé un changement de `rh/direction/grille-salaires.md` après le dernier `git pull` de bob
- **WHEN** bob pousse un commit sur `dev/`
- **THEN** le push est accepté, car la tête de la vue de bob n'a pas changé, et le commit de carole est le parent du commit de bob dans le dépôt amont

### Requirement: Historique linéaire
Chaque nouveau commit MUST avoir exactement un parent. Un commit de fusion MUST être refusé avec le code `fusion` et l'explication `refaites votre travail avec git pull --rebase`, car une fusion peut révéler du contenu antérieur à un octroi (capacité `vue-filtree`).

#### Scenario: git pull sans rebase puis push
- **GIVEN** bob a fait `git pull` sans `--rebase`, ce qui a créé un commit de fusion
- **WHEN** il lance `git push`
- **THEN** le push est refusé avec le code `fusion`

### Requirement: Droits requis pour écrire
Chaque chemin modifié MUST respecter, dans l'état des droits du commit de base : rôle au moins `write` pour un fichier ordinaire ; rôle `admin` sur D pour `D/.permissions` ; super-admin pour tout fichier sous `.org/`. Sinon le chemin est une écriture non autorisée.

#### Scenario: admin de dossier
- **WHEN** alice, `admin` sur `dev/`, pousse un `dev/.permissions` qui ajoute `"julien": write`
- **THEN** le push est accepté et julien a `write` sur `dev/` à l'opération suivante

#### Scenario: création d'un sous-dossier protégé
- **WHEN** carole, `admin` sur `rh/`, crée `rh/enquetes/.permissions` avec `inherit: false` et `"carole": admin`
- **THEN** le push est accepté, car son rôle sur `rh/enquetes/` est `admin` par héritage au commit de base

#### Scenario: super-admin qui modifie un groupe
- **WHEN** etienne ajoute `julien` à `members` de `.org/groups/rh.yaml` et pousse
- **THEN** le push est accepté

### Requirement: Refus unique des écritures non autorisées
Toute écriture non autorisée MUST être refusée avec le code `non-autorise` et l'explication `écriture non autorisée sur ce chemin`, identiques quel que soit le rôle détenu (`aucun`, `read`, `write`), que le chemin existe ou non, et quel que soit le fichier (ordinaire, `.permissions`, `.org/`). Elle MUST NOT être ignorée en silence. Ce code et ce message ne disent ni le rôle ni si le chemin existe (limite : exigence « Nom caché devinable par qui écrit dans le dossier »).

#### Scenario: écriture dans un dossier caché (05)
- **GIVEN** bob ne voit pas `rh/direction/`
- **WHEN** il crée `rh/direction/x.md` dans son clone et pousse
- **THEN** le push est refusé avec `remote: git-acl: refusé : rh/direction/x.md : non-autorise : écriture non autorisée sur ce chemin`
- **AND** le dépôt amont n'est pas modifié et son clone ne diverge pas

#### Scenario: même réponse pour un dossier qui n'existe pas
- **WHEN** bob, `read` sur `rh/`, crée `rh/nimportequoi/x.md` et pousse
- **THEN** le push est refusé avec exactement la même ligne, au chemin près : `remote: git-acl: refusé : rh/nimportequoi/x.md : non-autorise : écriture non autorisée sur ce chemin`

#### Scenario: lecteur qui modifie
- **WHEN** julien, `read` sur `rh/`, pousse une modification de `rh/politique-rh.md`
- **THEN** le push est refusé avec le code `non-autorise`

#### Scenario: membre write qui change les droits
- **WHEN** bob, `write` sur `dev/`, pousse un `dev/.permissions` qui ajoute `"julien": write`
- **THEN** le push est refusé avec `remote: git-acl: refusé : dev/.permissions : non-autorise : écriture non autorisée sur ce chemin`

#### Scenario: non super-admin qui modifie .org
- **WHEN** carole ajoute `julien` à `.org/groups/rh.yaml`, ou alice crée `.org/groups/plateforme.yaml`, et pousse
- **THEN** le push est refusé avec le code `non-autorise`

#### Scenario: modification d'un fichier lisible et d'un fichier invisible
- **GIVEN** la variante sans `@all` à la racine : `prestataire` écrit `company-brain/` et ne voit pas `.org/`
- **WHEN** il pousse un commit qui modifie `company-brain/SKILL.md` et `.org/admins.yaml` (fichier existant, absent de sa vue)
- **THEN** le push entier est refusé, avec une ligne `non-autorise` pour chacun des deux chemins
- **AND** rien n'est écrit dans le dépôt amont

### Requirement: Nom caché devinable par qui écrit dans le dossier
Le produit MUST NOT promettre qu'un refus ne révèle jamais l'existence d'un nom caché : une personne qui a le droit d'écrire dans un dossier peut tester si un nom caché existe dans ce dossier, car pousser à un nom libre est accepté et pousser à un nom caché est refusé. Elle peut le faire sans rien écrire, en ajoutant au même push un chemin refusé à coup sûr. C'est inhérent au contrôle des écritures ; la documentation SHALL le dire.

#### Scenario: claire teste un nom dans rh/
- **GIVEN** claire a `write` sur `rh/` et ne voit pas `rh/direction/`
- **WHEN** elle pousse `rh/direction/x.md`, puis `rh/zzz/x.md`
- **THEN** le premier push est refusé avec le code `non-autorise` et le second est accepté : claire sait que `rh/direction` existe et lui est fermé

#### Scenario: test sans rien écrire
- **GIVEN** claire n'a que `read` sur `dev/`
- **WHEN** elle pousse un commit qui modifie `dev/x.md` et crée `rh/zzz/x.md`, puis un autre qui modifie `dev/x.md` et crée `rh/direction/x.md`
- **THEN** les deux pushs sont refusés et rien n'est écrit
- **AND** le premier refus n'a qu'une ligne (`dev/x.md`), le second en a deux

### Requirement: Chemins proches d'un chemin du dépôt refusés
Un chemin poussé MUST être refusé avec le code `non-autorise` et l'explication unique des écritures non autorisées si lui ou l'un de ses dossiers parents est égal à un chemin du dépôt amont que la personne ne peut pas lire, ou s'il contient un tel chemin. josh peut en effet accepter un fichier au nom d'un dossier caché et écraser ce dossier (scénario 17).

#### Scenario: fichier au nom d'un dossier caché (17)
- **GIVEN** claire a `write` sur `rh/` et ne voit pas `rh/direction/`
- **WHEN** elle pousse un fichier nommé `rh/direction`
- **THEN** le push est refusé avec `remote: git-acl: refusé : rh/direction : non-autorise : écriture non autorisée sur ce chemin`
- **AND** `rh/direction/` et son contenu restent intacts dans le dépôt amont

### Requirement: Variantes de casse d'un chemin existant refusées
Un chemin poussé MUST être refusé avec le code `non-autorise` et l'explication unique des écritures non autorisées si lui ou l'un de ses dossiers parents ne diffère d'un chemin du dépôt amont, lisible ou non, que par la casse ou la forme Unicode. Cette règle ne vise pas un nom de fichier qui ne diffère de `.permissions` que par la casse : il est refusé avec le code `format` (capacité `format-permissions`, exigence « Un seul motif par chemin »).

#### Scenario: variante de casse d'un dossier caché (17)
- **WHEN** claire pousse `rh/Direction/plan.md`
- **THEN** le push est refusé avec la même explication `non-autorise`, car le dossier parent `rh/Direction` ne diffère de `rh/direction` que par la casse

#### Scenario: variante de casse d'un fichier lisible
- **GIVEN** `rh/politique-rh.md` existe et claire a `write` sur `rh/`
- **WHEN** claire pousse `rh/Politique-RH.md`
- **THEN** le push est refusé avec le code `non-autorise`

### Requirement: Noms ambigus, liens symboliques et sous-modules refusés
Deux chemins d'un même push qui ne diffèrent que par la casse ou la forme Unicode MUST être refusés avec le code `format` et l'explication `nom ambigu`. Les liens symboliques et les sous-modules (fichier `.gitmodules` compris) MUST être refusés partout avec le code `format` et l'explication `liens symboliques et sous-modules refusés`. josh transmet un lien symbolique tel quel et ignore en silence l'entrée d'un sous-module (scénario 17).

#### Scenario: deux noms qui ne diffèrent que par la casse
- **WHEN** bob pousse dans un même push `dev/Notes.md` et `dev/notes.md`, absents du dépôt amont
- **THEN** le push est refusé avec le code `format` et l'explication `nom ambigu`

#### Scenario: lien symbolique refusé (17)
- **WHEN** bob pousse `dev/lien` qui pointe vers `../rh/direction/grille-salaires.md`
- **THEN** le push est refusé avec le code `format` et l'explication `liens symboliques et sous-modules refusés`

#### Scenario: sous-module refusé (17)
- **WHEN** bob pousse un `.gitmodules` et une entrée de sous-module `dev/sm`
- **THEN** le push est refusé avec le code `format` pour chacun des deux chemins, et rien n'est écrit

### Requirement: Validation des fichiers de droits modifiés
Tout fichier de droits créé ou modifié MUST respecter la capacité `format-permissions` dans l'état produit par son commit ; sinon refus avec le code `format`. `.org/admins.yaml` MUST NOT être supprimé.

#### Scenario: fichier au format v2 complet refusé
- **WHEN** carole pousse un `rh/.permissions` qui contient `files:`
- **THEN** le push est refusé avec le code `format` (capacité `format-permissions`)

#### Scenario: suppression des super-admins refusée
- **WHEN** etienne pousse la suppression de `.org/admins.yaml`
- **THEN** le push est refusé avec le code `format` et l'explication `.org/admins.yaml est obligatoire`

### Requirement: Mêmes lecteurs pour tous les chemins d'un commit
Les chemins modifiés par un même commit MUST avoir les mêmes lecteurs au sens de la capacité `resolution-droits`, calculés dans l'état des droits produit par ce commit ; sinon refus avec le code `lecteurs-differents` et l'explication `séparez ce commit par dossier ; pour déplacer un fichier, renommez-le seul (git mv) puis modifiez-le dans un commit suivant`. Seule exception : l'exigence « Commit fait uniquement de déplacements ». Ce contrôle protège le message de commit.

#### Scenario: dossier ouvert et dossier personnel dans un même commit
- **GIVEN** `dev/` a pour lecteurs (vrai, {}) et `users/alice/` (faux, {alice, antoine, etienne})
- **WHEN** etienne pousse un commit qui modifie `dev/notes.md` et `users/alice/notes.md`
- **THEN** le push est refusé avec le code `lecteurs-differents`, même pour un super-admin

#### Scenario: politique RH et grille dans un même commit
- **GIVEN** `rh/` a pour lecteurs (vrai, {}) et `rh/direction/` (faux, {antoine, carole, etienne})
- **WHEN** carole pousse un commit qui modifie `rh/politique-rh.md` et `rh/direction/grille-salaires.md`
- **THEN** le push est refusé avec `remote: git-acl: refusé : rh/direction/grille-salaires.md : lecteurs-differents : séparez ce commit par dossier ; pour déplacer un fichier, renommez-le seul (git mv) puis modifiez-le dans un commit suivant`
- **AND** le même travail poussé en deux commits, un par dossier, est accepté

#### Scenario: déplacement avec modification vers un dossier fermé
- **WHEN** carole déplace `rh/notes-direction.md` vers `rh/direction/notes.md` et modifie son contenu dans le même commit, puis pousse
- **THEN** le push est refusé avec le code `lecteurs-differents` et l'explication qui dit de renommer d'abord, seul, puis de modifier dans un commit suivant
- **AND** un premier commit qui ne fait que `git mv rh/notes-direction.md rh/direction/notes.md`, suivi d'un second qui modifie `rh/direction/notes.md`, est accepté (exigence « Commit fait uniquement de déplacements »)

#### Scenario: dossiers aux mêmes lecteurs
- **WHEN** etienne pousse un commit qui modifie `dev/choix-tech.md` et `rh/politique-rh.md`
- **THEN** le push est accepté, car les deux chemins ont pour lecteurs (vrai, {})

#### Scenario: fermeture d'un dossier et autre changement dans un même commit
- **WHEN** carole pousse un commit qui crée `rh/enquetes/.permissions` (`inherit: false`, `"carole": admin`) et modifie `rh/politique-rh.md`
- **THEN** le push est refusé avec le code `lecteurs-differents`, car dans l'état produit par ce commit `rh/enquetes/` a pour lecteurs (faux, {antoine, carole, etienne})

### Requirement: Motif des lecteurs différents sans fuite
Le motif `lecteurs-differents` MUST n'être renvoyé que pour un push sans aucun refus `non-autorise` (exigence « Un seul motif par chemin ») : chaque chemin modifié est alors un chemin que la personne peut écrire, donc lire, au commit de base. La ligne SHALL citer le premier chemin modifié du commit dans l'ordre des octets, et lui seul. Sinon, mélanger un chemin libre et un chemin caché donnerait une réponse différente de celle d'un mélange de deux chemins libres.

#### Scenario: chemin caché ou chemin libre mélangé à un chemin inscriptible
- **GIVEN** bob lit `rh/` sans l'écrire, écrit `dev/` et ne voit pas `rh/direction/`
- **WHEN** il pousse un commit qui modifie `dev/a.md` et crée `rh/direction/x.md`, puis un commit qui modifie `dev/a.md` et crée `rh/zzz/x.md`
- **THEN** les deux pushs sont refusés avec une seule ligne, `non-autorise`, sur le chemin sous `rh/`, sans ligne `lecteurs-differents`
- **AND** bob ne peut pas en déduire que `rh/direction/` existe

### Requirement: Commit fait uniquement de déplacements
Un commit dont tous les changements sont des renommages exacts (détection décrite dans `openspec/changes/mvp-phase-1/design.md`, section 7) SHALL passer le contrôle des mêmes lecteurs si toutes ses destinations ont les mêmes lecteurs entre elles et si, pour chaque renommage de P vers Q, les lecteurs de Q sont inclus dans ceux de P (capacité `resolution-droits`), dans l'état produit par ce commit. Sinon ce contrôle MUST s'appliquer comme à tout commit. Les autres contrôles, dont les droits requis sur P et sur Q, restent inchangés.

#### Scenario: fichier déplacé vers un dossier fermé par un renommage seul (21)
- **GIVEN** carole a `write` sur `rh/` et `admin` sur `rh/direction/`
- **WHEN** elle pousse un commit qui ne fait que `git mv rh/notes-direction.md rh/direction/notes.md`
- **THEN** le push est accepté, car (faux, {antoine, carole, etienne}) est inclus dans (vrai, {})
- **AND** pour julien, qui lit `rh/` sans lire `rh/direction/`, ce commit est absent de la vue et les anciennes versions de `rh/notes-direction.md` aussi (capacité `vue-filtree`)

#### Scenario: dossier entier déplacé par un renommage seul
- **WHEN** carole pousse un commit qui ne fait que `git mv rh/projet-x rh/direction/projet-x`, dossier de trois fichiers sans `.permissions`
- **THEN** le push est accepté : trois renommages exacts, vers des destinations aux mêmes lecteurs, inclus dans ceux de la source

#### Scenario: renommage vers des lecteurs plus larges
- **WHEN** carole pousse un commit qui ne fait que `git mv rh/direction/bilan.md rh/bilan.md`
- **THEN** le push est refusé avec le code `lecteurs-differents`, car les lecteurs de `rh/` ne sont pas inclus dans ceux de `rh/direction/`

#### Scenario: renommages vers des destinations aux lecteurs différents
- **GIVEN** etienne, super-admin, peut écrire partout
- **WHEN** il pousse un commit qui ne fait que deux renommages exacts, `rh/a.md` vers `rh/direction/a.md` et `rh/b.md` vers `dev/b.md`
- **THEN** le push est refusé avec le code `lecteurs-differents` : chaque destination a des lecteurs inclus dans ceux de sa source, mais les deux destinations n'ont pas les mêmes lecteurs, et le message du commit serait visible des lecteurs de `dev/` qui ne lisent pas `rh/direction/`

#### Scenario: renommage accompagné d'un autre changement
- **WHEN** carole pousse un commit qui fait `git mv rh/notes-direction.md rh/direction/notes.md` et modifie `rh/politique-rh.md`
- **THEN** le push est refusé avec le code `lecteurs-differents`, car tous les changements du commit ne sont pas des renommages exacts

### Requirement: Contenu caché préservé
Un push MUST NOT modifier un chemin hors de la vue de la personne. Supprimer tout le contenu visible d'un dossier SHALL laisser intacts ses sous-dossiers cachés.

#### Scenario: suppression d'un dossier qui contient un sous-dossier caché (05)
- **GIVEN** un dossier `rh/archives/`, sans `.permissions`, contient `2025.md` et un sous-dossier `rh/archives/confidentiel/` en `inherit: false` que claire ne voit pas
- **WHEN** claire, `write` sur `rh/`, lance `git rm -r rh/archives` puis pousse
- **THEN** le push est accepté et `rh/archives/2025.md` est supprimé dans le dépôt amont
- **AND** `rh/archives/confidentiel/` et son contenu restent intacts dans le dépôt amont

### Requirement: Refus du dépôt amont
Si le dépôt amont ou josh-proxy refuse l'écriture (panne, règle GitHub), la passerelle MUST refuser le push avec le code `amont` et l'explication fixe `le dépôt amont a refusé l'écriture : réessayez après git pull --rebase`, sans relance automatique. Elle MUST NOT relayer le texte de ce refus, qui peut contenir le filtre (donc des noms cachés) ou des noms de branches ; le journal n'en garde que le code. Aucun commit partiel MUST rester écrit.

#### Scenario: règle GitHub qui refuse
- **GIVEN** une règle GitHub refuse les écritures sur `main` pendant une maintenance
- **WHEN** bob pousse un changement autorisé de `dev/choix-tech.md`
- **THEN** `git push` échoue avec le code `amont` et l'explication fixe, sans le texte renvoyé par GitHub ou par josh-proxy ni le jeton de service
- **AND** le journal contient le code `amont` et pas ce texte

### Requirement: Résultat du push relu dans le dépôt amont
Un push que josh-proxy déclare en échec peut avoir été écrit (scénario 19). Après chaque tentative d'écriture, la passerelle MUST relire la tête de `main` du dépôt amont et en déduire le résultat annoncé au client, jamais du seul code de retour de josh : réussi si le commit poussé figure dans la vue de la personne pour cette tête ; refusé (code `amont`) si la tête vaut encore le commit de base ; sinon refusé avec le code `amont` et un journal d'alerte.

#### Scenario: push écrit malgré un échec annoncé par josh (19)
- **GIVEN** josh-proxy renvoie une erreur après avoir écrit le commit de bob dans le dépôt amont
- **WHEN** la passerelle relit la tête de `main`
- **THEN** `git push` de bob réussit, et un `git fetch` de bob ne reçoit aucun commit nouveau

#### Scenario: échec réel
- **GIVEN** josh-proxy renvoie une erreur et la tête de `main` vaut encore le commit de base
- **WHEN** la passerelle relit la tête
- **THEN** `git push` de bob échoue avec le code `amont` et rien n'est écrit

### Requirement: Messages sans fuite
Aucun message de refus, d'erreur de format ou d'indisponibilité MUST nommer un chemin, un groupe ou un fichier que le demandeur ne peut pas lire. Le chemin cité dans un refus de push est toujours un chemin que la personne a elle-même poussé ; un message qui cite un autre fichier (par exemple `groupe « rh-directors » encore utilisé par rh/direction/.permissions`) n'est possible que pour un super-admin, qui lit tout.

#### Scenario: refus d'un push hors vue
- **WHEN** bob pousse `rh/direction/notes.md`
- **THEN** le message cite `rh/direction/notes.md` mais ne dit pas si ce dossier existe ni qui le lit

### Requirement: Taille d'un fichier limitée comme sur GitHub
Un chemin dont un nouveau commit du push contient une version de plus de 100 Mio (104 857 600 octets), seuil où GitHub refuse un fichier, MUST être refusé avec le code `fichier-trop-gros` et l'explication `fichier de plus de 100 Mio, refusé par GitHub (Git LFS non pris en charge)`, sans rien écrire. La passerelle fait ce contrôle elle-même : elle ne relaie pas le texte d'un refus amont. Un fichier de 100 Mio ou moins SHALL être accepté sans avertissement.

#### Scenario: fichier juste au-dessus du seuil
- **WHEN** bob pousse un commit qui ajoute `dev/demo.mp4` de 104 857 601 octets (100 Mio et 1 octet)
- **THEN** le push est refusé avec `remote: git-acl: refusé : dev/demo.mp4 : fichier-trop-gros : fichier de plus de 100 Mio, refusé par GitHub (Git LFS non pris en charge)`
- **AND** le dépôt amont n'est pas modifié

#### Scenario: fichier au seuil accepté
- **WHEN** bob pousse un commit qui ajoute `dev/demo.mp4` de 104 857 600 octets (100 Mio exactement)
- **THEN** le push est accepté, sans message d'avertissement de la passerelle

#### Scenario: gros fichier ajouté puis supprimé dans le même push
- **WHEN** bob pousse deux commits : le premier ajoute `dev/demo.mp4` de 150 Mio, le second le supprime
- **THEN** le push est refusé avec le code `fichier-trop-gros` sur `dev/demo.mp4`, car GitHub refuserait le fichier présent dans le premier commit

#### Scenario: gros fichier dans un dossier caché
- **WHEN** claire, qui ne voit pas `rh/direction/`, pousse `rh/direction/x.bin` de 150 Mio
- **THEN** le push est refusé avec une seule ligne, de code `non-autorise` (exigence « Un seul motif par chemin »)

### Requirement: Taille d'un push limitée comme sur GitHub
Un push dont le paquet reçu (objets compressés envoyés par `git`) dépasse 2 Gio (2 147 483 648 octets), limite d'un push chez GitHub, MUST être refusé avec le code `push-trop-gros` et l'explication `push de plus de 2 Gio, refusé par GitHub : poussez en plusieurs fois`, sans rien écrire dans le dépôt amont. Les octets reçus au-delà de ce seuil MUST NOT être stockés dans le dépôt temporaire. Un paquet de 2 Gio ou moins SHALL être contrôlé normalement.

#### Scenario: push juste au-dessus du seuil
- **WHEN** bob pousse en une fois des commits sur `dev/` dont le paquet fait 2 Gio et 1 Mio, chaque fichier faisant moins de 100 Mio
- **THEN** le push est refusé avec la seule ligne `remote: git-acl: refusé : refs/heads/main : push-trop-gros : push de plus de 2 Gio, refusé par GitHub : poussez en plusieurs fois`
- **AND** le dépôt amont n'est pas modifié, et le dossier temporaire du push n'a jamais dépassé 2 Gio de paquet reçu

#### Scenario: push juste en dessous du seuil
- **WHEN** bob pousse en une fois des commits sur `dev/` dont le paquet fait 2 Gio moins 1 Mio, chaque fichier faisant moins de 100 Mio
- **THEN** la passerelle ne refuse pas le push pour sa taille et applique les autres contrôles

### Requirement: Gros fichiers et Git LFS non pris en charge
Git LFS (extension qui stocke les gros fichiers hors du dépôt) n'est pas pris en charge au MVP : la passerelle SHALL répondre HTTP 404 à ses demandes (capacité `vue-filtree`) et traiter un fichier de pointeur LFS comme un fichier ordinaire. Un fichier de plus de 100 Mio ne peut donc pas être stocké dans le dépôt, comme sur GitHub sans LFS ; la documentation MUST le dire.

#### Scenario: pointeur LFS poussé
- **WHEN** bob pousse `dev/maquette.psd` sous forme de pointeur LFS (petit fichier texte), avec LFS activé sur son poste
- **THEN** le pointeur est contrôlé et écrit comme un fichier ordinaire, et l'envoi du contenu vers `/company-brain.git/info/lfs/…` reçoit HTTP 404

### Requirement: Auteurs non contrôlés
La passerelle SHALL transmettre l'auteur et le committer de chaque commit tels quels, sans les comparer à l'identité authentifiée ; la trace fiable de qui a poussé est son journal (capacité `image-deployable`). Un commit écrit hors passerelle, possible seulement si un administrateur du dépôt GitHub lève la règle de branche de `main` (capacité `image-deployable`), échappe à tous les contrôles de cette capacité.

#### Scenario: auteur déclaré différent
- **WHEN** bob pousse un commit dont l'auteur déclaré est « Carole Petit »
- **THEN** le push est traité selon les droits de bob, l'auteur « Carole Petit » est conservé, et le journal enregistre `bob` comme auteur du push


### Requirement: Format et priorité des refus
Chaque refus de push SHALL s'écrire `remote: git-acl: refusé : <chemin> : <code> : <explication>`, une ligne par motif. Pour un même chemin, la passerelle MUST appliquer la priorité stricte `non-autorise` > `format` > `lecteurs-differents` : un chemin que la personne ne peut pas écrire ne reçoit jamais `format` ; un push qui contient au moins un refus `non-autorise` ne reçoit jamais `lecteurs-differents`. Aucun refus MUST révéler l'existence, le nom ou les lecteurs d'un chemin, d'un groupe ou d'un fichier que la personne ne lit pas (zéro fuite d'information). Décision : [ADR-002](../../../docs/adr/ADR-002-controle-push.md).

#### Scenario: non-admin qui pousse un .permissions cassé (M13)
- **WHEN** bob, `read` sur `rh/`, pousse un `rh/.permissions` au YAML cassé
- **THEN** le push est refusé avec la seule ligne `remote: git-acl: refusé : rh/.permissions : non-autorise : écriture non autorisée sur ce chemin`, sans ligne `format`

#### Scenario: chemin interdit et commit mixte (M07)
- **WHEN** bob pousse un commit qui modifie `dev/notes.md` (`write`) et `rh/politique-rh.md` (`read`)
- **THEN** le push est refusé avec une seule ligne `non-autorise` sur `rh/politique-rh.md`, jamais `lecteurs-differents`

#### Scenario: même réponse pour un dossier caché et un dossier inexistant (A11, A12)
- **WHEN** bob crée `rh/direction/x.md` (caché), puis `rh/nimportequoi/x.md` (inexistant), et pousse chacun
- **THEN** les deux refus ont exactement le même code et la même explication, au chemin près
