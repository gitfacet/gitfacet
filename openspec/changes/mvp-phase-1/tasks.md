## 0. Déjà fait

- [x] 0.1 Banc josh (josh-proxy : serveur qui calcule les vues filtrées) `tests/phase0/` : 22 scénarios sur josh-proxy `r26.08.28` épinglé par digest (empreinte de version), dont le durcissement des trois réglages `uploadpack.*` (scénario 12)
- [x] 0.2 Banc d'identité `tests/idp/` : 29 cas verts, vérificateur de référence `tests/idp/verifier.mjs`, faux fournisseurs fait main et `navikt/mock-oauth2-server` 7.0.1
- [x] 0.3 Formes de filtre : période sans accès `<G:empty` et dernière période seulement (scénario 13), « tout sauf » par `:exclude[…]` seul, aussi avec coupure (scénario 14), dossier ouvert dans un dossier fermé et ré-inclusion imbriquée (scénario 15) ; table dans `design.md` section 7
- [x] 0.4 Branches et étiquettes (scénario 16) : josh sert toutes les références à travers une vue ; fuite d'une branche non fusionnée malgré la coupure ; `@refs/heads/main` limite la lecture, pas l'écriture
- [x] 0.5 Noms piégés (scénario 17) : un fichier au nom d'un dossier caché l'écrase si l'exclusion porte une barre finale ; règle « exclusion sans barre finale » ; casse, lien symbolique, sous-module
- [x] 0.6 Vue épinglée et garde au push (scénario 18) : adresse `@<commit de 40 caractères>` ; push par cette adresse refusé si `main` a bougé ; faille `-o force`
- [x] 0.7 Limite des paquets (scénario 19) : échec au 17e push, push « en échec » pourtant écrit, regroupement à chaud vérifié, commande interdite identifiée
- [x] 0.8 Barres finales et épinglage avec coupure (scénario 20) : formes de 14 et 15 avec chemin caché sans barre finale (mêmes vues, mêmes identifiants), règle « chemin caché sans barre finale, chemin visible avec » ; adresse épinglée combinée à `:rev` (mêmes identifiants, avance rapide, push accepté ou refusé)
- [x] 0.9 Fichier déplacé vers un dossier fermé (scénario 21) : fuite des anciennes versions sans masquage, forme de filtre qui les masque, combinaison avec un octroi et ordre obligatoire des bornes de `:rev`, deux déplacements à deux commits, dossier masqué fichier par fichier depuis la sortie de la commande de détection (un fichier supprimé avant le déplacement reste visible), vue d'agent composée `:[…]`, réorganisation interne à un dossier caché sans effet sur l'identifiant de tête, copie existante, détection des déplacements par `git log --find-renames=100%` (insensible à `diff.renameLimit`) ; un `git mv` poussé à travers josh arrive dans le dépôt amont comme un renommage exact seul
- [x] 0.10 Coût d'une restriction de dossier (scénario 22) : mise à jour forcée, volume retéléchargé presque égal à un clone neuf sur un dépôt de 47 Mio (environ 50 Mo), réalignement d'une copie (sans commit local, `pull --rebase`, correctif) et nettoyage du disque

## E. Première étape : proxy minimal, fournisseur `dev` et CLI

Ordre de construction **acté par l'échange du 9/12/2026** : on construit d'abord la CLI avec le fournisseur d'identité trivial `dev` (le jeton est l'identifiant), derrière un proxy minimal ; le fournisseur `oidc` (section 5) vient ensuite. La tâche 1 reste la condition pour continuer au-delà (décision n°8). Les numéros des autres sections sont gardés pour ne pas casser les renvois ; la tâche 3.1 est déplacée ici.

- [ ] 3.1 Appliquer le choix du langage de la passerelle (`design.md`, question T2 ; Rust évoqué dans l'échange du 9/12/2026, à confirmer) et créer le squelette du projet
- [ ] E.1 Proxy minimal : lit le jeton dans le mot de passe HTTP Basic (contrôle 18), le remet à la brique d'identité, répond 401 avec `WWW-Authenticate` sur un refus, et relaie `clone` et `fetch` vers josh-proxy local ; les droits et la vue filtrée arrivent avec les sections 3, 4 et 6. Instance de développement seulement, sur un dépôt de test
- [ ] E.2 Interface interne de la brique d'identité (capacité `identite`, « Interface de la brique d'identité », « Forme de l'identité rendue », « Jeton invisible du reste du produit ») : entrée = le jeton seul, sortie = identité typée (personne, agent désigné par son email, agent désigné par son identifiant), refus (401) ou « indisponible » (503, sans repli), aucun accès au dépôt (D33, D34) ; recherche d'un agent dans `.org/agents.yaml` selon le type reçu ; écrite pour permettre plus tard un fournisseur « appel externe » sans autre changement (question T10)
- [ ] E.3 Fournisseur `dev` et ses garde-fous : `IDENTITY_PROVIDER` (`oidc` par défaut, valeur exacte `dev` seule acceptée), jamais choisi par repli, avertissement au démarrage, champ `fournisseur` dans chaque ligne de journal, arrêt au démarrage si une variable `OIDC_*` est présente, `PUBLIC_URL` et `ORG_DOMAIN` ignorées avec avertissement ; agents résolus par le cœur dans `.org/agents.yaml` (« Agents reconnus par le cœur »)
- [ ] E.4 Tests du fournisseur `dev` : chaque scénario des exigences `dev` de la capacité `identite` (identifiant conforme accepté ; `Alice`, `élodie`, espace en tête, jeton vide et jeton d'identité Google refusés ; `agent-brain` déclaré accepté, `agent-inconnu` refusé ; `IDENTITY_PROVIDER` absent → `oidc`, `Dev` et `test` refusés ; aucun repli depuis une configuration `oidc` incomplète ; arrêt sur une variable `OIDC_*` en `dev` ; avertissement complet)
- [ ] E.5 Tests de conformité à l'interface, un même jeu de cas lancé contre chaque fournisseur (`dev` ici, `oidc` à la tâche 5.8) : réponse = identité typée de forme valide, refus ou « indisponible » ; refus et réponse mal formée ou sans type → 401 ; « indisponible » → 503 sans `WWW-Authenticate` ; email sans exactement un `@` → 401 ; agent désigné par son email `agent-brain` jamais reconnu comme l'agent `agent-brain` ; compte d'agent non déclaré → 401 ; jeton absent du journal et jamais transmis à josh-proxy ni au dépôt amont ; même identité → même vue
- [ ] E.6 CLI (capacité `cli`, proposée ; `design.md`, section 3, « La CLI ») : connexion à une passerelle désignée par son domaine, déconnexion, « qui suis-je », assistant d'identifiants de git pour cette seule adresse ; avec `dev`, la connexion enregistre l'identifiant choisi comme jeton ; périmètre avec `oidc` : question T12
- [ ] E.7 Documenter le fournisseur `dev` avec ses quatre avertissements (développement seulement ; n'importe qui prend n'importe quelle identité ; jamais exposé à un réseau non maîtrisé ; jamais branché sur un dépôt qui contient des données réelles ou sensibles)
- [ ] E.8 Faire trancher la question T11 (refus des requêtes relayées en `dev`) et, si elle est retenue, l'ajouter aux exigences et aux tests E.4
- [ ] E.9 Tests de la capacité `cli` : jeton gardé par passerelle ; connexion en `dev` sans aucune requête vers un fournisseur d'identité ; `get` sans réponse pour un autre protocole, hôte ou port ; jeton absent de la configuration de `git` ; jeton effacé après un 401, gardé après un 503 ; « qui suis-je » avec et sans connexion

## 1. Preuve du montage du push et de la garde sur la tête (bloquant)

Les moyens sont établis au niveau de josh (tâches 0.6 et 0.7) ; reste à les construire dans la passerelle et à les prouver de bout en bout.

- [ ] 1.1 Ajouter au banc `tests/phase0/` une passerelle minimale qui reçoit un push dans un dépôt temporaire rempli avec la vue, applique un contrôle préalable (`pre-receive`, programme lancé par Git avant d'accepter un push) et transmet les commits à josh par l'adresse épinglée sur la tête H lue au début du push
- [ ] 1.2 Vérifier : push accepté arrivé au bon chemin, aucune divergence, résultat amont renvoyé au client (y compris un refus amont), à travers une vue simple et une vue coupée dans le temps (comme les scénarios 04 et 07) ; l'adresse épinglée combinée à `:rev` est vérifiée sur josh seul (scénario 20), reste à la vérifier à travers la passerelle
- [ ] 1.3 Vérifier : un refus du contrôle préalable n'écrit rien dans le dépôt amont et affiche les lignes `remote: git-acl: refusé : …` dans `git push`
- [ ] 1.4 Écriture liée à la tête contrôlée : **établi au niveau de josh** (scénario 18 : push par l'adresse épinglée sur H refusé si `main` a bougé, commit ajouté visible ou caché). Reste : le faire par la passerelle, et vérifier qu'un commit arrivé pendant le push donne le refus `amont` sans rien écrire. Repli seulement si ce montage échoue : la passerelle pousse elle-même vers le dépôt amont avec une garde sur la tête
- [ ] 1.5 Lecture liée à la tête du calcul : **établi au niveau de josh** (scénario 18 : l'adresse épinglée sert la vue de H même si `main` a avancé, et n'annonce qu'une référence). Reste : relais par la passerelle avec réécriture de l'annonce en `HEAD` et `refs/heads/main`, à travers une vue coupée dans le temps
- [ ] 1.6 Mesurer le coût d'un push (récupération de la vue) sur le dépôt de ~50 Mo du scénario 11 ; décider d'un cache par instance dans `/tmp` si besoin
- [ ] 1.7 Conclure (on continue ou on s'arrête) sur le montage et la garde ; en cas d'échec, documenter le repli avant d'aller plus loin
- [ ] 1.8 Résultat relu : provoquer un échec de josh après écriture (limite des paquets, scénario 19) et vérifier que la passerelle annonce le push réussi d'après la tête amont

## 2. Scénarios du banc josh

- [x] 2.1 Scénario 16 : branches et étiquettes annoncées par josh-proxy
- [x] 2.2 Scénario 17 : fichier portant le nom d'un dossier caché, variantes de casse, lien symbolique, sous-module
- [x] 2.3 Scénario 18 : vue liée à un commit amont précis, garde contre une tête amont qui a bougé, `-o force`
- [x] 2.4 Scénario 19 : limite des 32 fichiers de paquet et remède
- [ ] 2.5 Scénario de bout en bout de la règle de visibilité : filtres calculés par l'algorithme de `design.md` section 7 pour un dossier fermé supprimé, son `.permissions` supprimé, renommé, ouvert (`inherit: false` → `true`), et octroi → révocation → nouvel octroi ; vérifier qu'aucune ancienne version n'est visible ; ré-inclusion sur trois niveaux (les formes de 14 et 15 sans barre finale sur les chemins cachés sont vérifiées par le scénario 20)
- [ ] 2.6 Scénario : un état des droits invalide puis corrigé ne coupe pas la période d'accès (`design.md` D12)
- [x] 2.7 Scénario 20 : formes de 14 et 15 sans barre finale sur les chemins cachés, voisin au nom proche, fichier au nom d'un dossier ; adresse épinglée avec coupure dans le temps
- [ ] 2.8 Scénario : ce que josh-proxy fait d'un commit signé (signature gardée, retirée ou invalidée dans la vue), pour savoir si le MVP peut promettre quoi que ce soit sur les commits signés
- [ ] 2.10 Scénario de bout en bout des fichiers déplacés (D28) : filtres calculés par l'algorithme de `design.md` section 7 (étape « Déplacements retenus » avec ses deux conditions, bornes triées dans l'ordre de l'historique) pour un déplacement en chaîne, un déplacement non retenu (réorganisation interne à un dossier non lu, chemin jamais lu), un dépôt déjà utilisé avec renommage et fusion avant le commit de migration (vue servie, commençant au commit de migration), un homonyme antérieur (sur-masquage), un dossier d'arrivée fermé plus tard, un déplacement combiné à un octroi et à une révocation ; vérifier qu'aucune ancienne version n'est visible et que les déplacements non détectés (renommage avec modification, suppression puis ajout) se comportent comme décrit dans « Déplacement non détecté »
- [ ] 2.9 Avant toute montée de version de josh-proxy (`r26.12.04` est sorti le 8/12/2026) : passage vert du banc `tests/phase0/` avec `STRICT_OBSERVATIONS=1` (tout écart de comportement de josh fait alors échouer le banc)
- [ ] 2.11 Avant toute montée de version de git dans l'image : rejouer la détection des déplacements (scénario 21 et tâche 2.10) et comparer les déplacements trouvés et les identifiants de vue avec la version épinglée ; une différence change des vues chez des lecteurs (mise à jour forcée), à annoncer avant la mise en service

## 3. Format et validation des fichiers de droits

- [ ] 3.2 Lecteur YAML 1.2 (format texte des fichiers de droits) strict : document unique, sans ancres, alias, étiquettes ni clés en double, booléens `true` et `false` seulement, valeurs nulles refusées ; taille contrôlée avant toute analyse, 64 Kio (65 536 octets) au plus par fichier de droits (D27), refus `format` avec la taille constatée et la limite ; tests : 65 536 octets accepté, 65 537 refusé, fichier trop gros dans un dossier non inscriptible (`non-autorise` seul)
- [ ] 3.3 Validateurs de `.permissions`, `.org/admins.yaml`, `.org/groups/<nom>.yaml`, `.org/agents.yaml` selon `specs/format-permissions/spec.md`, avec les messages exacts
- [ ] 3.4 Contrôles de cohérence : groupes cités existants, groupe supprimé encore utilisé, `all.yaml` réservé, agents préfixés `agent-` et absents des groupes, au moins un super-admin (aucun plafond de dossiers à droits propres : décision D26 de `design.md`)
- [ ] 3.5 Tests unitaires : chaque scénario de `format-permissions`, et les fichiers actuels de `brain/` refusés avec le bon message

## 4. Résolution des droits

- [ ] 4.1 Algorithme de rôle sur un état des droits (super-admins, héritage, `inherit: false`, rôle le plus fort, aucun accès par défaut)
- [ ] 4.2 Règles de `.org/` (lecture humains seulement, écriture super-admins seulement) et des `.permissions` (lecture si `read` sur le dossier)
- [ ] 4.3 Ensemble des lecteurs d'un chemin (`specs/resolution-droits/spec.md`)
- [ ] 4.4 Tests unitaires : tous les scénarios de `resolution-droits` sur `brain/` migré

## 5. Identité : fournisseur `oidc` (après l'étape E)

- [ ] 5.1 Porter les 18 contrôles de `tests/idp/verifier.mjs` dans le fournisseur `oidc` (le contrôle 18 et la déclaration des agents étant faits par le cœur, étape E), avec la configuration `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `PUBLIC_URL`, `ORG_DOMAIN`, les durées fixes (60 s, 3600 s) ; le fournisseur ne rend que des agents désignés par leur email (exactement un `@`) et rend « indisponible » quand l'émetteur ou ses clés ne répondent pas
- [ ] 5.2 Refuser les humains dont l'identifiant commence par `agent-`, et les agents hors `.gserviceaccount.com` quand l'émetteur est Google
- [x] 5.3 **Absorbée par E.1** (rien à faire ici) : lecture du jeton dans le mot de passe HTTP Basic (identifiant et mot de passe envoyés par `git`), réponse 401 (non authentifié) avec `WWW-Authenticate`
- [ ] 5.4 Page de connexion : redirection vers le fournisseur (code d'autorisation avec PKCE, protection standard contre le vol du code), cookie `__Host-` `HttpOnly` `Secure` `SameSite=Lax` de 10 min pour `state`, `nonce` et vérificateur, page de résultat en `Cache-Control: no-store, private`
- [ ] 5.5 Émetteur injoignable : processus en vie, `/ready` en 503, nouvelles tentatives ; requêtes Git avec un jeton d'identité bien formé en 503 (« indisponible »), jamais 401 ; rotation de clés pendant une panne de l'adresse des clés (503 pour la nouvelle clé, ancienne clé toujours acceptée)
- [ ] 5.6 Adapter `tests/idp/` à la configuration du MVP (destinataires = `OIDC_CLIENT_ID` + `PUBLIC_URL`, agents dans `.org/agents.yaml`, durées fixes) et le faire tourner contre la passerelle réelle ; les cas 2 et 26 passent par le second client OAuth `gitacl-cli` (une application déclarée chez Google, à ne pas confondre avec la CLI de l'étape E), que le MVP n'accepte plus : les refaire avec le client web, sauf si la question T12 retient l'option B ; ajouter un cas d'email en majuscules (`Alice@acme.test` → `alice`)
- [ ] 5.7 Documenter l'obtention d'un jeton d'agent (`gcloud auth print-identity-token --audiences=<PUBLIC_URL> --include-email`, ou serveur de métadonnées avec `format=full`) ; le vérifier contre le vrai Google dès qu'un compte de service de test existe
- [ ] 5.8 Faire passer le fournisseur `oidc` par les tests de conformité à l'interface de la tâche E.5
- [ ] 5.9 Étude, hors MVP : fournisseur OpenID Connect générique (Clerk, Auth0, Okta, Microsoft Entra, Keycloak), paramétrage des contrôles propres à Google listés dans `design.md`, section 3
- [ ] 5.10 Vérifier dans la documentation de Clerk ce que contiennent ses jetons (émetteur et document de découverte, algorithme, email et sa vérification, champ d'organisation, jetons pour des programmes) avant d'annoncer sa compatibilité

## 6. Lecture (vue filtrée)

- [ ] 6.1 Lecture de la tête H de `main` et des états des droits de l'historique à chaque requête HTTP ; refus d'une demande qui ne correspond plus à la tête lue (le client recommence) ; cache autorisé seulement s'il est indexé par l'identifiant de H
- [ ] 6.6 Mesurer la fréquence des clones qui échouent parce que la tête a changé entre deux requêtes, sur un dépôt qui reçoit un commit toutes les quelques secondes
- [ ] 6.2 Calcul des dossiers à droits propres de tout l'historique, des cellules, des débuts de période et du filtre (`design.md` section 7), avec la règle des états invalides (D12)
- [ ] 6.3 Relais vers josh-proxy local avec le jeton de service, par l'adresse épinglée sur H (`<dépôt>.git@<H><filtre>.git`) ; chemins cachés écrits sans barre finale, chemins visibles avec (D23) ; adresse unique `/<nom>.git`, 404 sinon (LFS compris) ; liste des références construite par la passerelle (`HEAD` et `refs/heads/main` seulement)
- [ ] 6.4 Refus 503 si un fichier de droits est invalide à la tête (message détaillé aux seuls super-admins), si `main` contient une fusion après la plus ancienne coupure, ou, pour la seule identité concernée, si sa vue ne peut pas être calculée ou servie (jamais de repli vers une vue plus large) ; refus 403 si la vue est vide
- [ ] 6.5 Tests de bout en bout : tous les scénarios de `vue-filtree`
- [ ] 6.7 Mesurer sur le banc `tests/phase0/` la taille de filtre que josh-proxy accepte et le coût en temps d'un clone et d'un fetch selon le nombre de dossiers à droits propres et de périodes ; consigner le plafond technique constaté comme limite connue (`design.md` section 7) et fixer le seuil au-delà duquel la passerelle écrit une alerte dans le journal, sans refus
- [ ] 6.8 Mesurer la longueur de filtre et d'adresse atteinte quand beaucoup de fichiers ont été déplacés hors d'un dossier lu vers un chemin non lu (chaque déplacement retenu ajoute un chemin au filtre, par exemple un dossier de mille fichiers) ; constater si josh-proxy accepte encore la vue et consigner le plafond comme limite connue (`design.md` section 7) ; à défaut, étudier un compactage par dossier

## 7. Push (contrôle avant écriture)

- [ ] 7.1 Montage et garde retenus à la tâche 1 ; commit de base = tête amont lue au début de la requête qui reçoit les commits ; écriture par l'adresse épinglée, vers `refs/heads/main` seulement ; dépôt temporaire propre au push, accessible au seul processus, supprimé à la fin quel que soit le résultat, sans objet partagé avec un autre push
- [ ] 7.2 Contrôles : options de push refusées (capacité non annoncée, aucune option transmise à josh), branche, avance rapide, historique linéaire, droits requis, chemins piégés (nom d'un chemin caché, casse ou forme Unicode du chemin ou d'un dossier parent, liens symboliques, sous-modules), format, mêmes lecteurs (seulement si aucun refus `non-autorise`), avec l'exception du commit fait uniquement de renommages exacts vers des lecteurs inclus (D29), tailles calquées sur GitHub : fichier de plus de 100 Mio (`fichier-trop-gros`), paquet de plus de 2 Gio (`push-trop-gros`, rien de stocké au-delà du seuil) ; un seul motif par chemin ; tout ou rien
- [ ] 7.3 Messages de refus au format `remote: git-acl: refusé : <chemin> : <code> : <explication>`, 20 lignes au plus ; un seul message `non-autorise` pour toute écriture non autorisée ; aucun nom de chemin, groupe ou fichier que la personne ne peut pas lire ; explication de `lecteurs-differents` avec le conseil de déplacer un fichier seul (`git mv`) puis de le modifier dans un commit suivant
- [ ] 7.4 Refus amont : code `amont` avec un message fixe, sans relayer le texte de josh ou de GitHub (le journal ne garde que le code), sans relance automatique
- [ ] 7.5 Tests de bout en bout : tous les scénarios de `controle-push`, dont ceux du commit fait uniquement de déplacements (D29) ; scénario de 10 pushs simultanés, y compris pendant un regroupement du dépôt interne de josh (le regroupement à chaud n'est prouvé que pendant des clones, scénario 19)
- [ ] 7.6 Résultat annoncé au client déterminé en relisant la tête de `main` du dépôt amont, jamais d'après le seul code de retour de josh
- [ ] 7.7 Mesurer, sur Cloud Run, la mémoire et le dossier temporaire consommés par un push de près de 2 Gio (dépôt temporaire, paquet, objets décompressés), et dimensionner l'instance en conséquence (prérequis de déploiement, `design.md` section 10) ; vérifier si un refus prononcé pendant la réception (taille annoncée, ou seuil franchi) reste affiché par `git push` ou coupe la connexion, et retenir l'arrêt le plus précoce qui garde le message lisible
- [ ] 7.8 Vérifier sur un dépôt GitHub de test les seuils retenus (D26) : fichier de 100 Mio accepté et de 100 Mio et 1 octet refusé ; push de 2 Gio accepté ou refusé selon ce que GitHub mesure, après reconstruction des commits par josh

## 8. Image

- [ ] 8.1 Image unique amd64 et arm64 (processeurs Intel/AMD et ARM) : passerelle + josh-proxy `r26.08.28` par digest, git à une version épinglée et journalisée au démarrage, images de base par digest, utilisateur non administrateur, système de fichiers en lecture seule hors `/tmp`
- [ ] 8.2 josh-proxy lancé sur `127.0.0.1` seulement avec les trois réglages durcis par variables `GIT_CONFIG_*` (variables que Git lit comme des réglages)
- [ ] 8.3 Lecture et validation de la configuration au démarrage (avec `oidc` : 6 variables obligatoires, 3 facultatives ; avec `dev` : 2 obligatoires, arrêt si une variable `OIDC_*` est présente, `PUBLIC_URL` et `ORG_DOMAIN` ignorées avec avertissement) : arrêt sur erreur de configuration, attente sur panne de réseau ; messages sans secret ; si la question T8 retient l'application GitHub, la configuration change (identifiant de l'application, identifiant d'installation, clé privée) et la passerelle renouvelle elle-même son jeton d'une heure, en mémoire seulement
- [ ] 8.4 `/healthz` et `/ready` selon `specs/image-deployable/spec.md` : code de réponse seul, détail dans le journal ; liste exacte des adresses servies, 404 pour toute autre ; en-têtes `Cache-Control: no-store, private` et `Vary: Authorization` sur toute réponse
- [ ] 8.5 Entretien du dépôt interne de josh-proxy avec la commande vérifiée par le scénario 19 (`design.md` section 3), lancée dès 20 fichiers de paquet, sous un verrou qui l'empêche de coïncider avec la transmission d'un push ; jamais `git repack -a -d` sans `--cruft` ; test : plus de 40 pushs de suite sur une même instance
- [ ] 8.6 Journal JSON (texte structuré), une ligne par opération, sans jeton, contenu, chemin ni message de commit
- [ ] 8.7 Mesure sur Cloud Run (hébergement de conteneurs de Google) : démarrage à froid, lecture et push à chaud, sur 50 puis 200 Mo, comparée au tableau de `docs/roadmap.md`

## 9. Bout en bout

- [ ] 9.1 Banc qui réunit l'image, un dépôt amont protégé et le faux fournisseur d'identité fait main (cas négatifs, rotation de clés) et `navikt/mock-oauth2-server` (parcours navigateur)
- [ ] 9.2 Rejouer `brain/` migré avec alice, bob, carole, claire, julien, zoé, etienne, antoine et `agent-brain`, et vérifier le tableau de traçabilité de `design.md` section 13 ; mettre à jour chaque ligne « à écrire »

## 10. Mise en conformité des données et des documents

- [ ] 10.1 Migrer `brain/` **directement sur GitHub, en un seul commit, par un super-admin, avant l'activation de la règle de branche** (étape 1 de l'« Ordre de mise en service », `design.md` section 10 ; la passerelle refuse toute opération tant que la tête est au format actuel) : retirer `files:`, `push_mode` et `owners`, supprimer `.org/groups/all.yaml`, ajouter `antoine` à `.org/admins.yaml`, créer `.org/agents.yaml`, ajouter `"agent-brain": read` dans `company-brain/.permissions`, déplacer `rh/grille-salaires.md` dans `rh/direction/` avec son `.permissions` (`design.md` section 6), et mettre à jour `brain/company-brain/SKILL.md` (qui cite `rh/grille-salaires.md` et `push_mode: pr`)
- [ ] 10.2 Aligner `docs/permissions.schema.json` (profil MVP plus strict, ou note qui renvoie à la spec) et vérifier que les `.permissions` de `brain/` migré y restent valides
- [ ] 10.3 Aligner `docs/permissions-spec.md`, `docs/architecture.md`, `docs/protocol.md`, `docs/roadmap.md` et `README.md` sur les écarts de `design.md` section 11, après la réunion
- [ ] 10.4 Documenter pour les utilisateurs : installer la CLI et se connecter, obtenir un jeton, cloner, renouveler, purger son poste après révocation, limites de taille de GitHub (fichier de 100 Mio au plus, push de 2 Gio au plus, Git LFS non pris en charge), refaire un clone après un nouvel octroi, `git pull --rebase`, réaligner sa copie après une réécriture et nettoyer son disque (commandes de `design.md` section 7, scénario 22), déplacer un fichier vers un dossier aux lecteurs différents (`git mv` seul dans son commit, puis modification dans un commit suivant), conduite à tenir pour un contenu confidentiel
- [ ] 10.5 Prérequis de déploiement (`design.md` section 10) : règle de branche sur `main` (bloquer les mises à jour, la suppression et les écritures forcées, historique linéaire) avec la seule identité de la passerelle en exemption (D30), activée après le commit de migration et avant le démarrage de la passerelle ; lecture du dépôt GitHub réservée aux super-admins et à la passerelle ; aucune application tierce qui écrit ; identité de la passerelle limitée au seul dépôt (forme selon la question T8) ; client OAuth web Google avec l'adresse `PUBLIC_URL/auth/callback` (fournisseur `oidc` ; une instance pour des utilisateurs réels n'utilise jamais `dev`), comptes de service des agents dans un projet Google Cloud de l'entreprise, sans clé exportée, avec la liste nominative des personnes et services autorisés à les utiliser
- [ ] 10.6 Désigner le dépôt amont réel du premier déploiement (`design.md`, question T6) et, s'il est déjà utilisé, trancher le sort de son historique antérieur (question T9) ; `brain/` n'est qu'un jeu de données d'exemple rangé dans ce dépôt
- [ ] 10.7 Essai réel sur un dépôt GitHub de test (`design.md` section 10, « Ce que garantit la règle de branche ») : vérifier que la règle de branche bloque une modification de fichier dans l'interface web, une écriture par l'API et la fusion d'une demande de fusion ; quelle offre GitHub elle exige pour un dépôt privé ; si l'identité exemptée échappe aussi aux règles d'envoi par chemin ; que la passerelle écrit bien avec l'identité exemptée ; dérouler une fois la procédure de secours
- [ ] 10.8 Étudier (proposition, pas une exigence) une vérification au démarrage de la passerelle, par l'interface de GitHub qui liste les règles d'une branche, que la règle de `main` est active et n'exempte que la passerelle, avec une alerte dans le journal sinon

## 11. Sort de `examples/`, `site/` et `web/` (décisions n°6 et n°7)

Le sort de `web/` (question T7) sera tranché plus tard par Étienne ; les tâches 11.1 à 11.3 attendent cette décision.

- [ ] 11.1 Supprimer `examples/company-repo/` (`brain/` seule fixture)
- [ ] 11.2 Retirer ou protéger le déploiement public de `web/` sur Vercel (hébergeur web), puis supprimer `web/` du dépôt
- [ ] 11.3 `site/index.html` : le mettre à jour au format MVP ou le supprimer, selon la décision d'Étienne
