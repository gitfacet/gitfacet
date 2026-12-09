# Conception — MVP phase 1 de git-acl

Les exigences normatives sont dans `specs/*/spec.md`. Ce document explique les choix, rattache chacun aux décisions ouvertes de `docs/decisions-a-trancher.md`, et liste ce qui reste à prouver.

Vocabulaire utilisé ici : le **dépôt amont** est le dépôt GitHub qui fait foi. **josh-proxy** est le serveur du projet josh (https://github.com/josh-project/josh) qui calcule à la volée une version filtrée d'un dépôt Git ; `josh-core` est la bibliothèque qui contient ce calcul. Un **filtre** est l'expression qui dit à josh quoi garder. La **vue** d'une identité est le dépôt filtré qu'elle reçoit. L'**état des droits** d'un commit est le contenu de ses fichiers de droits (`.org/` et les `.permissions`). Un **dossier fermé** est un dossier dont le `.permissions` contient `inherit: false`. Une **opération Git** est un `clone`, `fetch` ou `push` complet. Le **jeton de service** (ou jeton amont) est le jeton qui donne à la passerelle l'accès au dépôt GitHub. Un **jeton d'identité** est la preuve signée par Google de qui est la personne (détail dans la capacité `identite`). **MVP** : produit minimum utilisable. Cloud Run et Fly sont des plateformes qui hébergent des conteneurs et les arrêtent quand ils ne servent pas. Le **digest** d'une image est son empreinte, qui désigne une version exacte. Codes HTTP cités : 401 non authentifié, 403 interdit, 404 introuvable, 503 service indisponible.

## 1. Contexte

- La conception (`README.md`, `docs/`) vise trois phases : partage par dossier et par fichier, demandes de fusion, gros fichiers. Elle repose sur `josh-core` embarqué et sur une syntaxe de filtre jamais essayée.
- Le banc `tests/phase0/` (josh-proxy `r26.08.28`, 20 scénarios) a établi ce que josh fait vraiment : syntaxe de filtre réelle, fuite d'objets cachés dans la version livrée, push hors vue ignoré en silence, limites (commit mixte, historique non linéaire, révocation). Les scénarios 16 à 20 ont ajouté :
  - **16** : josh annonce et sert à travers une vue **toutes** les branches et étiquettes ; une branche créée avant une coupure dans le temps et non fusionnée y échappe (fuite) ; l'adresse `…@refs/heads/main…` limite la lecture à `main` mais pas l'écriture ; un push vers une autre branche est accepté.
  - **17** : avec une exclusion écrite avec barre finale (`:exclude[::rh/direction/]`), un fichier poussé nommé `rh/direction` **écrase le dossier caché** dans le dépôt amont ; sans barre finale, même vue et push ignoré ; casse différente : dossier distinct ; lien symbolique transmis ; sous-module ignoré en silence.
  - **18** : l'adresse épinglée `…@<commit amont de 40 caractères>…` sert la vue d'un commit précis, et un push par cette adresse est refusé si `main` a bougé ; c'est le moyen de lier lecture et écriture au calcul des droits. **Faille** : l'option de push `-o force` force l'écriture dans le dépôt amont et efface des commits cachés.
  - **19** : au-delà de 32 fichiers de paquet, tout push échoue, **mais le push déclaré en échec est écrit** ; une commande de regroupement à chaud répare sans changer les vues.
  - **20** : les formes de 14 et 15 écrites avec les chemins cachés sans barre finale donnent les mêmes vues et les mêmes identifiants de commit, n'excluent pas un voisin au nom proche (`rh/direction-publique/`) et laissent passer les pushs ; mais un fichier poussé au nom d'un dossier écrase le contenu caché qu'il contient si ce dossier est écrit avec barre finale dans une exclusion (aussi dans les formes imbriquées de 15) ou sans barre finale dans une inclusion qui contient une exclusion. L'adresse épinglée combinée à `:rev` donne les mêmes identifiants que la vue non épinglée, avance en rapide, accepte un push si `main` n'a pas bougé et le refuse sinon.
- Le banc `tests/idp/` (29 cas verts) a fixé la vérification d'identité sans secret ni état.
- Reste à construire et à prouver : la passerelle qui reçoit le push, le contrôle, puis le transmet à josh par l'adresse épinglée (tâche 1). Sur josh seul, l'adresse épinglée fonctionne aussi à travers une vue coupée dans le temps (scénario 20).

## 2. Objectifs et non-objectifs

**Objectifs**
1. Une vue filtrée sûre en lecture : aucun objet d'un chemin caché, rien d'antérieur à l'octroi d'un droit.
2. Un push contrôlé : refus explicite, tout ou rien, avec le même code et le même message pour toute écriture non autorisée, qui ne disent ni le rôle ni si le chemin existe (limite : qui écrit dans un dossier peut tester si un nom caché y existe, section 7).
3. Un format de droits court, sans option acceptée puis ignorée.
4. Une image unique, sans état, configurable par variables d'environnement.

**Non-objectifs** : voir le tableau « Hors périmètre du MVP » de `proposal.md`. En particulier : pas de droits par fichier, pas de demandes de fusion, pas d'interface web au-delà de la page de connexion, pas de `josh-core` embarqué, pas d'effacement du contenu déjà cloné.

## 3. Architecture

```text
 Poste ou bac à sable                Conteneur git-acl (une image, sans état)                  GitHub
 ───────────────────                 ───────────────────────────────────────────────           ──────────────
 git clone/fetch/pull ──HTTPS──▶  PORT  ┌───────────────────────────────────────────┐
 git push            ──(jeton en      │ Passerelle git-acl (seul port exposé)        │
                       mot de passe)  │  1. vérifie le jeton d'identité ─────────────┼──▶ Google (clés publiques)
 navigateur ──────── GET / ─────────▶ │  2. lit la tête H de main et les états       │
   (page de connexion)               │     des droits de l'historique ──────────────┼──┐
                                      │  3. calcule le filtre de la personne pour H  │  │
                                      │  4a. lecture : annonce main et HEAD seuls,   │  │
                                      │      sert la vue de H via josh               │  │
                                      │  4b. push : reçoit dans /tmp, contrôle,      │  │
                                      │      écrit avec H pour parent, sinon rien    │  │
                                      │  5. entretient le dépôt interne de josh      │  │
                                      └──────────────┬───────────────────────────────┘  │
                                                     │ http://127.0.0.1 + filtre         │
                                                     │ + jeton de service                 │
                                      ┌──────────────▼───────────────────────────────┐  │
                                      │ josh-proxy r26.08.28 (non modifié,           │  │
                                      │ 3 réglages durcis, local seulement)          ├──┴──▶ dépôt amont
                                      └──────────────────────────────────────────────┘        (main)
                                      /tmp : cache de josh et dépôts temporaires, perdus au redémarrage
```

**Lecture** : la passerelle authentifie, lit la tête H de `main`, calcule le filtre pour H (section 7), vérifie que l'historique est linéaire depuis la plus ancienne coupure, puis relaie l'opération vers l'adresse épinglée sur H, `http://127.0.0.1:<port>/<dépôt>.git@<H><filtre>.git`, avec le jeton de service. Cette adresse sert la vue de H même si `main` a avancé, et n'annonce que `HEAD` et `refs/heads/_<H>` (scénario 18) : la lecture est donc limitée de fait à un seul commit de `main`. La passerelle construit elle-même la liste des références annoncées au client (`HEAD` et `refs/heads/main` seulement, avec l'identifiant de la vue de H) au lieu de relayer celle de josh, et refuse toute demande d'une autre référence. L'adresse ordinaire, elle, servirait toutes les branches et étiquettes du dépôt amont, et une branche non fusionnée échappe à la coupure dans le temps (scénario 16). Le client ne choisit jamais le filtre (scénario 10).

**Une requête, une tête** : un clone ou un fetch fait plusieurs requêtes HTTP (annonce des références, puis demande des objets), et la passerelle ne garde rien entre elles. Chaque requête relit donc la tête de `main` et calcule sur elle ; si la tête a changé entre deux requêtes d'une même opération, la demande qui ne correspond plus est refusée et le client recommence. Sur un dépôt très actif, un clone peut ainsi échouer ponctuellement (mesure : tâche 6.6).

**Réponses jamais mises en cache** : la même adresse renvoie un contenu différent selon la personne ; toute réponse porte donc `Cache-Control: no-store, private` (aucun navigateur ni intermédiaire ne la garde) et `Vary: Authorization` (la réponse dépend des identifiants envoyés). Adresses servies : page de connexion `/`, retour de connexion `/auth/callback`, points de contrôle `/healthz` et `/ready` (code de réponse seul, détail dans le journal, car ils sont publics), et les trois adresses Git du dépôt ; toute autre adresse reçoit 404.

**josh-proxy durci** : trois réglages Git (`uploadpack.allowAnySHA1InWant`, `allowReachableSHA1InWant`, `allowTipSHA1InWant`) sont remis à faux par variables d'environnement au lancement de josh ; sans cela, il donne n'importe quel objet caché demandé par son identifiant (scénario 12).

**Push** (moyens établis au niveau de josh ; montage dans la passerelle à construire et à prouver, tâche 1) :
1. La passerelle refuse un push qui porte des options (`-o …`) : elle n'annonce pas cette possibilité au client et n'en transmet jamais à josh, qui exécute `-o force` (écriture forcée qui efface des commits cachés) et `-o base=…` (création de branche) (scénarios 16 et 18).
2. Elle lit la tête H (commit de base) et prépare un dépôt temporaire qui contient la vue de la personne pour H. Ce dépôt est propre au push (dossier à part, accessible au seul processus de la passerelle, aucun objet partagé avec un autre push) et supprimé à la fin quel que soit le résultat. Sur Cloud Run, `/tmp` est en mémoire : chaque dépôt temporaire consomme la mémoire de l'instance. Un push pouvant atteindre 2 Gio, limite de GitHub (D26), la mémoire et le dossier temporaire de l'instance doivent être dimensionnés pour le recevoir (tâche 7.7, prérequis de déploiement n° 7).
3. Elle y fait tourner `git receive-pack` (le programme Git qui reçoit un push) avec un contrôle préalable (`pre-receive`) qui applique la capacité `controle-push` à chaque nouveau commit : seule `refs/heads/main` est acceptée (josh accepterait une autre branche, scénario 16), et un chemin poussé qui est, contient ou est contenu dans un chemin caché est refusé (josh peut écraser un dossier caché, scénario 17).
4. Si tout passe, elle pousse les commits vers `refs/heads/main` de josh par l'adresse épinglée sur H : josh les écrit avec H pour parent, et refuse si `main` a bougé depuis H, que le commit ajouté soit visible ou caché (scénario 18). Repli si ce montage échoue : obtenir de josh les commits amont reconstruits et les pousser soi-même vers GitHub avec une garde sur la tête.
5. Elle relit la tête de `main` du dépôt amont pour déterminer le résultat annoncé au client : josh peut déclarer en échec un push qu'il a écrit (scénario 19).
6. Les filtres utilisés ne déplacent jamais les chemins : les chemins de la vue sont les vrais chemins, le contrôle peut se faire sur la vue.

**Taille d'un push** (D26) : la passerelle compte les octets du paquet pendant la réception et n'en stocke aucun au-delà de 2 Gio (exigence de la capacité `controle-push`). **Objectif**, pas encore exigence faute de preuve : refuser le plus tôt possible, dès la taille annoncée par la requête quand elle dépasse le seuil, ou dès le franchissement du seuil, sans attendre la fin de la réception. Reste à vérifier que `git push` affiche alors le message de refus au lieu d'une connexion coupée (tâche 7.7). Le seuil s'applique au paquet reçu du client ; josh reconstruit les commits avant de les envoyer à GitHub, dont la mesure peut donc différer légèrement : au voisinage du seuil, GitHub peut encore refuser, et la personne reçoit alors le refus `amont` (tâche 7.8).

**Entretien de josh** : josh-proxy `r26.08.28` ajoute un fichier de paquet par clone et deux par push dans son dépôt interne ; au-delà de 32, tout push échoue (le 17e push après un démarrage à vide, à 34 paquets), et l'option `--gc` de josh ne regroupe qu'au démarrage puis toutes les 60 minutes (scénario 19). La passerelle lance dès 20 paquets, avec une marge sous la limite, en tant qu'utilisateur de josh et sous un verrou qui l'empêche de coïncider avec la transmission d'un push, la commande vérifiée à chaud (1 paquet ensuite, mêmes identifiants de vue, pushs rétablis, clones simultanés sans erreur). Le regroupement à chaud n'est prouvé que pendant des clones, pas pendant des pushs : d'où le verrou, et le test de pushs simultanés (tâche 7.5).

```sh
GIT_ALTERNATE_OBJECT_DIRECTORIES=<dossier de josh>/mirror/objects \
  git -C <dossier de josh>/overlay repack -d -n -l --cruft --no-write-bitmap-index
```

La variable déclare le miroir de josh comme réserve d'objets ; sans elle, un regroupement pendant une requête échoue parfois, sans dégât. **Interdit** : `git repack -a -d` sans `--cruft`, qui supprime les objets du dépôt interne (il n'a aucune branche) et le rend inutilisable. Redémarrer le conteneur répare aussi, mais arrêter le seul processus josh arrête tout le conteneur de l'image josh ; ce n'est pas un moyen d'entretien.

## 4. Décisions prises dans cette proposition

| # | Décision | Alternative écartée | Raison |
|---|---|---|---|
| D1 | josh-proxy tel quel dans l'image, derrière la passerelle | embarquer `josh-core` dès le MVP | josh-proxy est prouvé par le banc `tests/phase0/` ; `josh-core` reste l'évolution (contrôle plus fin) |
| D2 | La passerelle reçoit et contrôle le push avant de l'écrire | laisser josh-proxy recevoir le push | josh-proxy n'a aucun point de contrôle avant d'écrire et ignore en silence les écritures hors vue (scénario 05) |
| D3 | Trois réglages `uploadpack.*` forcés à faux | josh-proxy tel que livré | tel que livré, il donne n'importe quel objet caché demandé par son identifiant (scénario 12) |
| D4 | Droits par dossier seulement, `files:` refusé | garder `files:` en corrigeant ses failles | décision n°1, option A : coût et failles documentés ; un sous-dossier en `inherit: false` cache même le nom |
| D5 | Tout ce que le MVP n'applique pas est refusé à la validation, y compris `push_mode` et `history_on_grant` quelle que soit leur valeur | accepter la seule valeur sans effet | un admin ne doit jamais croire protégé ce qui ne l'est pas ; une clé sans effet n'apporte rien (décisions n°2 et n°3) |
| D6 | `@all` intégré = toute personne humaine du domaine | garder `.org/groups/all.yaml` | une liste à tenir à jour en double de Google Workspace ; un nouvel arrivant oublié ne voit rien. **Conséquence à valider** : un nouvel arrivant voit tout l'historique des dossiers ouverts à `@all` |
| D7 | Agents déclarés dans `.org/agents.yaml`, identifiant préfixé `agent-`, jamais couverts par `@all` ni membres d'un groupe | variable d'environnement (banc `tests/idp/`) ; agents dans `@all` ou dans des groupes | les droits restent dans le dépôt, auditables ; le préfixe empêche un humain de prendre l'identité d'un agent ; un agent reçoit ses droits explicitement, par son identifiant. **Limite** : qui peut obtenir un jeton pour le compte de service devient cet agent ; ce contrôle se fait dans Google Cloud, pas dans git-acl (prérequis de déploiement, section 10) |
| D8 | `.org/` lisible par toute personne humaine, par aucun agent, modifiable par les seuls super-admins ; clé `owners` des groupes refusée | `.org/` régi par le `.permissions` racine ; propriétaires de groupe | une règle fixe évite qu'un `.permissions` racine expose ou cache `.org/` par accident ; sans propriétaires, une seule règle d'écriture sur `.org/` |
| D9 | Un seul push = un ensemble de commits contrôlés sur le commit de base, tout ou rien | contrôle commit par commit avec écriture partielle | pas de demi-état dans le dépôt amont ; on ne s'accorde pas un droit pour l'utiliser dans le même push |
| D10 | Commits de fusion refusés au push ; lecture refusée (503) si `main` en contient après une coupure | accepter les fusions | une branche fusionnée après un octroi montre son contenu antérieur (scénario 06) |
| D11 | Commits dont les chemins n'ont pas les mêmes lecteurs refusés, sans contournement | option de contournement de `docs/permissions-spec.md` | le message d'un commit mixte est visible en entier de tous les lecteurs de chaque chemin (scénario 03) ; l'option n'a jamais été définie |
| D12 | Un état des droits invalide au milieu de l'historique est transparent : on y lit un chemin si on le lit dans les états valides précédent et suivant ; sans état valide précédent, aucun droit | « invalide = aucun droit » (voir T3) | une faute faite sur GitHub puis corrigée ne coupe pas l'accès de tout le monde ; l'historique de `brain/` antérieur à la migration reste invisible |
| D13 | Pas de relance automatique d'un push refusé par le dépôt amont | relance courte (3 à 5 essais) de `docs/protocol.md` | concurrence non testée ; la personne refait `git pull --rebase` |
| D14 | Connexion navigateur sans secret propre : `state`, `nonce` et vérificateur PKCE (valeur secrète qui protège le code de connexion) dans un cookie `__Host-`, `HttpOnly`, `Secure`, `SameSite=Lax` de 10 min | session signée par une clé de la passerelle | aucune clé à gérer ni à faire tourner ; plusieurs instances fonctionnent sans partage |
| D15 | Journal sans chemins de fichiers | journal avec chemins | un nom de fichier peut être confidentiel ; le code de refus suffit au diagnostic |
| D16 | Visibilité définie commit par commit (règle de la section 7), sur tous les dossiers qui ont porté un `.permissions` dans l'historique | dossiers à droits propres pris à la tête seulement | sinon supprimer, renommer ou ouvrir un dossier fermé expose tout son passé |
| D17 | Un seul code (`non-autorise`) et un seul message pour toute écriture non autorisée, qui ne disent ni le rôle ni si le chemin existe ; un seul motif par chemin ; le contrôle des mêmes lecteurs n'a lieu que si le push n'a aucun refus `non-autorise` | codes `hors-vue`, `write-requis`, `admin-requis`, `org` distincts | la différence entre « hors vue » et « write requis » prouvait l'existence d'un dossier caché, comme un motif `lecteurs-differents` ajouté ou non selon le chemin caché. Limite assumée : qui écrit dans un dossier peut tester si un nom caché y existe (section 7) |
| D24 | Refus amont rendu avec un message fixe ; le journal ne garde que le code | relayer le texte de josh ou de GitHub | ce texte peut contenir le filtre, donc des noms cachés, ou des noms de branches |
| D25 | Décisions de droits prises par requête HTTP, sur la tête lue par cette requête ; une demande qui ne correspond plus à la tête est refusée | un seul état pour toute une opération Git | une opération fait plusieurs requêtes et la passerelle ne garde aucun état entre elles |
| D18 | Seule la dernière période d'accès ininterrompu est montrée | montrer toutes les périodes d'accès | conséquence directe de D16 ; un clone d'une période antérieure ne peut plus avancer en rapide (scénario 13) |
| D19 | Valeurs fixes : tolérance d'horloge 60 s, durée de vie maximale d'un jeton 3600 s ; pas de niveau de journal réglable | variables de réglage | moins de configuration à tester |
| D20 | Lecture et écriture relayées à josh par l'adresse épinglée sur la tête H du calcul (`@<H>`) | adresse ordinaire, avec relecture de la tête et refus si elle a bougé | josh sert la vue de H et refuse un push si `main` a bougé (scénario 18) : la garde est faite par josh, sans fenêtre entre la vérification et l'écriture ; vérifié aussi avec une coupure dans le temps (scénario 20) |
| D21 | Un push qui porte des options (`-o …`) est **refusé**, pas débarrassé de ses options : la passerelle n'annonce pas cette possibilité, `git` refuse donc lui-même avant d'envoyer | retirer les options et continuer | une option acceptée puis ignorée trompe la personne (même principe que D5) ; josh exécute `-o force` et `-o base` (scénarios 16, 18) |
| D22 | Résultat du push déterminé en relisant la tête amont | se fier au code de retour de josh | josh peut déclarer en échec un push qu'il a écrit (scénario 19) |
| D23 | Un chemin caché (celui qu'une exclusion retire) s'écrit sans barre finale, un chemin visible (inclusion, ré-inclusion) avec : `:exclude[::d]`, `:[::a/]:exclude[::a/d]`, `:exclude[:[::d]:exclude[::d/ouvert/]]` | barre finale partout, ou nulle part | mêmes vues et mêmes identifiants dans tous les cas (scénario 20), mais josh accepte un fichier poussé au nom `d` et écrase le contenu caché de `d` si `d` porte une barre finale dans une exclusion (scénarios 17, 20) ou si l'inclusion qui contient l'exclusion n'en porte pas (`:[::a]:exclude[::a/d]`, scénario 20) ; la passerelle refuse de toute façon ce fichier (capacité `controle-push`) |
| D26 | **Limites calquées sur celles de GitHub — tranché par Antoine le 9/12/2026** (ancienne question T5). Pour le **contenu du dépôt** (taille d'un fichier, taille d'un push), la passerelle applique les seuils de refus de GitHub, ni plus stricts ni plus larges, en les vérifiant elle-même avant toute écriture, et n'y ajoute aucun plafond (ni nombre de dossiers à droits propres, ni nombre de périodes). Il reste **une seule limite propre**, sur les fichiers de configuration des droits de la passerelle : 64 Kio par fichier de droits (D27) ; les seuils d'avertissement et les recommandations de GitHub ne sont pas reproduits au MVP. Détail : tableau « Limites retenues » ci-dessous | push de 50 Mo, 100 dossiers à droits propres pour toute la vie du dépôt, 50 périodes par personne, valeurs propres au produit | la passerelle ne doit pas être plus restrictive que GitHub ; et sans contrôle propre, un fichier trop gros pour GitHub donnerait le refus `amont`, au message fixe (D24), incompréhensible pour la personne |
| D27 | **Taille d'un fichier de droits limitée à 64 Kio — gardée, tranché par Antoine le 9/12/2026**. 1 Kio (kibioctet) = 1 024 octets : 65 536 octets au plus par fichier de droits (`.org/admins.yaml`, `.org/groups/<nom>.yaml`, `.org/agents.yaml`, `.permissions`), refus `format` au-delà (capacité `format-permissions`, exigence « Taille d'un fichier de droits limitée ») | relever la borne à 1 Mio ; retirer toute borne | ces fichiers sont relus et analysés à chaque requête, et leur historique est parcouru pour calculer les vues : la borne garde ce coût petit et prévisible. 64 Kio suffisent largement (ordres de grandeur sous le tableau « Limites retenues ») |

### Limites retenues (D26)

Unités de la documentation de GitHub : 1 Mio (mébioctet) = 1 048 576 octets ; 1 Gio (gibioctet) = 1 024 Mio ; 1 Mo = 1 000 000 octets. Relevé du 9/12/2026. Unité de la limite propre (D27) : 1 Kio (kibioctet) = 1 024 octets.

| Limite | Valeur chez GitHub | Bloquant chez GitHub | Appliquée par la passerelle | Page GitHub |
|---|---|---|---|---|
| Taille d'un fichier | refus au-delà de 100 Mio | oui | **oui** : code `fichier-trop-gros` | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github |
| Taille d'un fichier : avertissement | au-delà de 50 Mio | non (avertissement) | non | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github |
| Taille d'un objet Git (fichier, liste de dossier, commit) | 1 Mo recommandé ; refus au-delà de 100 Mo | oui au-delà de 100 Mo | **oui pour les fichiers** (seuil de 100 Mio de la page des gros fichiers) ; une liste de dossier ou un commit de cette taille n'est pas contrôlé : GitHub le refuse, d'où le refus `amont` | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Taille d'un push | 2 Gio (« 2GB » sur la page des limites) | oui | **oui** : code `push-trop-gros` | https://docs.github.com/en/get-started/using-git/troubleshooting-the-2-gb-push-limit ; https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Fichier ajouté par le navigateur | 25 Mio | oui, dans l'interface web seulement | sans objet (pas d'interface d'écriture web) | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github |
| Taille du dépôt | moins de 1 Go idéalement, moins de 5 Go fortement recommandé ; 10 Go sur disque recommandé au plus | non | non | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github ; https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Entrées dans un même dossier | 3 000 | non | non | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Profondeur de dossiers | 50 | non | non | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Nombre de branches | 5 000 | non | sans objet (`main` seule) | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Rythme des pushs | 6 par minute et par dépôt | non | non | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Rythme des lectures Git | 15 par seconde et par dépôt | non | non | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Taille d'un fichier de droits (limite propre, D27) | sans équivalent | sans objet | **oui** : 64 Kio (65 536 octets), code `format` | sans objet |

Les deux pages de GitHub n'emploient pas la même unité pour le fichier (100 Mio, 100 Mo) ni pour le push (2 Gio, « 2GB ») : la passerelle retient la valeur de la page dédiée (100 Mio, 2 Gio), à confirmer sur un dépôt GitHub de test (tâche 7.8). Sans plafond propre, le nombre de dossiers à droits propres et de périodes n'est borné que par ce que josh-proxy accepte : au-delà, la vue de l'identité concernée est indisponible (capacité `vue-filtree`, exigence « Vue impossible à calculer ou à servir » ; mesure : tâche 6.7).

**Taille d'un fichier de droits (D27)**. Les fichiers de droits sont relus et analysés à chaque requête, et l'historique de leurs modifications est parcouru pour calculer les vues ; une borne de 64 Kio garantit que ce coût reste petit et prévisible. Ordres de grandeur, estimés à partir des exemples de la section 6 et qui dépendent de la longueur des identifiants : environ 4 000 membres par groupe (ligne `  - jean.dupont` de 16 octets, une par membre) ; environ 2 900 identités nommées une par une dans un `.permissions` (ligne `  "jean.dupont": write` de 23 octets) ; de l'ordre de 1 000 agents dans `.org/agents.yaml` avec une ligne comme celle de l'exemple (62 octets, car chaque ligne porte l'adresse d'un compte de service), et plutôt 800 avec des adresses plus longues (80 octets). La limite ne plafonne pas le nombre de personnes de l'organisation (`@all` est intégré, le nombre de groupes est libre) ; la table des agents est le seul fichier où elle plafonne un total.

## 5. Les 8 décisions ouvertes

| N° | Question | Option retenue ici | Conséquence |
|---|---|---|---|
| 1 | Garder `files:` dès le MVP ? | **A** : par dossier seulement, `files:` refusé | `brain/rh/grille-salaires.md` passe dans `rh/direction/` en `inherit: false` ; plus de diff sémantique des `.permissions` ni de contrôle « entrée orpheline » |
| 2 | `push_mode: pr` en phase 1 ? | **A**, renforcée : la clé `push_mode` est refusée quelle que soit sa valeur, y compris dans `.org/admins.yaml` | les fichiers de `brain/` qui la contiennent sont corrigés ; tout push va directement sur `main` |
| 3 | `inherit: false` réinitialise-t-il `history_on_grant` ? | **sans objet au MVP** : la clé `history_on_grant` est refusée quelle que soit sa valeur | à trancher avant la phase 3 ; recommandation inchangée (option A) |
| 4 | Dossier sans admin local ? | **A** : autorisé, les super-admins administrent ; au moins un super-admin garanti par le format | même règle pour tout dossier ; plus de contrôle d'« auto-exclusion » hors `.org/admins.yaml` |
| 5 | Format des identités ? | **B** : identifiant = partie de l'email avant `@`, domaine unique `ORG_DOMAIN`, minuscules ; agents par `.org/agents.yaml` | conforme à l'étude d'identité ; un externe ou un second domaine exigera un format `version: 3` (option A gardée en question ouverte) |
| 6 | `web/` : une image ou deux services ? | **A** : une seule image ; seule interface web = page de connexion servie par la passerelle | `web/` (application Next.js, hébergée sur Vercel) hors MVP ; le déploiement public Vercel est à retirer ou protéger : **décision d'Antoine** |
| 7 | Doublons `brain/` / `examples/`, `site/` / `web/` ? | **A** : `brain/` seule fixture, `examples/company-repo/` supprimé ; recommandation : supprimer `web/`, garder `site/` seulement s'il est mis à jour, sinon le supprimer | une seule source d'exemples ; plus de site au format v1 qui contredit la spec |
| 8 | Go sur la phase 0 ? | **Go MVP sous condition de la tâche 1** (montage du push et garde sur la tête) ; bancs josh et identité verts | critère assoupli par rapport à `docs/roadmap.md` : démarrage à froid sur Cloud Run et concurrence mesurés pendant le MVP, sans bloquer |

## 6. Format des fichiers : exemples complets

Liste normative des champs, types, défauts et refus : capacité `format-permissions`. Voici `brain/` migré au format MVP. `brain/` est un jeu de données d'exemple rangé dans ce dépôt ; le dépôt amont réel du premier déploiement reste à désigner (question T6).

```yaml
# .org/admins.yaml               (push_mode retiré)
version: 1
admins:
  - antoine
  - etienne
```

```yaml
# .org/groups/dev.yaml            (rh.yaml, rh-directors.yaml, managers.yaml : même forme ; owners retiré)
version: 1
members:
  - alice
  - bob
```

```yaml
# .org/agents.yaml                (nouveau)
version: 1
agents:
  "brain-reader@acme-ci.iam.gserviceaccount.com": agent-brain
```

```yaml
# .permissions                    (racine)
version: 2
grants:
  "@all": read
  "etienne": admin
```

```yaml
# company-brain/.permissions      (push_mode retiré ; "agent-brain": read ajouté)
version: 2
grants:
  "@dev": write
  "agent-brain": read
```

```yaml
# dev/.permissions                (files: retiré)
version: 2
grants:
  "@dev": write
  "alice": admin
```

```yaml
# rh/.permissions                 (files: retiré ; @managers perd son write sur politique-rh.md)
version: 2
grants:
  "@all": read
  "@rh": write
  "@rh-directors": admin
```

```yaml
# rh/direction/.permissions       (nouveau ; grille-salaires.md déplacé ici)
version: 2
inherit: false
grants:
  "@rh-directors": admin
```

`.org/groups/all.yaml` est supprimé (`@all` est intégré). `brain/company-brain/SKILL.md`, qui cite `rh/grille-salaires.md` et `push_mode: pr`, est mis à jour dans le même commit.

## 7. Calcul du filtre

### Règle

Un chemin est visible dans un commit pour une identité si et seulement si elle a le droit de le lire dans l'état des droits de ce commit **et** dans tous les états des droits suivants jusqu'à la tête (capacité `vue-filtree`, exigence « Règle de visibilité »). `.org/` est à part : visible pour un humain à partir du premier état des droits valide de l'historique (pas avant), jamais pour un agent.

### Algorithme

1. **États des droits** : on suit `main` par le premier parent, de la racine à la tête H. Seuls les commits qui modifient `.org/` ou un `.permissions` changent l'état. Un état invalide est remplacé par la règle D12.
2. **Dossiers à droits propres** : Z = tous les dossiers qui portent un `.permissions` dans **au moins un** état de l'historique, plus la racine.
3. **Cellules** : chaque chemin appartient au plus profond dossier de Z qui le contient ; une cellule est donc un dossier de Z moins ses sous-dossiers de Z. Dans un état donné, le rôle est le même pour tous les chemins d'une cellule (ils ont les mêmes dossiers à `.permissions` au-dessus d'eux), ce qui permet de ne calculer que par cellule.
4. **Début de période** de chaque cellule : le plus ancien commit de droits G tel que la cellule est lisible dans tous les états de G à H. Pas lisible à H : jamais visible. Lisible depuis le premier commit : pas de coupure.
5. **Périodes** : une par début distinct G1 < G2 < … < Gk ; la période i montre les cellules dont le début est ≤ Gi.
6. **Forme** : `:~(history="no-splice")[:rev(<G1:F0,<G2:F1,…,_:Fk)]`. Se lit : « pour les commits antérieurs à G1, garder F0 ; antérieurs à G2, garder F1 ; … ; pour les autres (`_`), garder Fk » ; `history="no-splice"` empêche josh de recoller l'historique antérieur. Les Gi sont des identifiants de commit complets (40 caractères). F0 vaut `empty` si rien n'est visible avant G1. Sans aucune coupure : Fk seul.
7. **Expression d'une période** (formes du tableau ci-dessous) : si la cellule racine est visible, `:exclude[…]` des sous-arbres cachés ; sinon, composition `:[…]` des sous-arbres visibles. Un sous-arbre caché qui contient une cellule visible s'écrit `:[::d]:exclude[::d/visible/]` (ré-inclusion à l'intérieur de l'exclusion), et ainsi de suite en descendant. Un chemin caché s'écrit **sans barre finale**, un chemin visible **avec** (D23). `.org/` est ajouté pour un humain à partir du premier état valide (il compte comme une cellule dont le début de période est ce commit), exclu pour un agent.

Exemple, carole devenue directrice RH au commit G, tout le reste étant visible depuis le premier commit :
`:~(history="no-splice")[:rev(<G:exclude[::rh/direction],_:nop)]` (`nop` : filtre qui ne change rien).

### Formes de filtre et d'adresse vérifiées sur josh-proxy `r26.08.28`

| Forme | Usage | Preuve |
|---|---|---|
| `::d/` | un dossier | 01 |
| `:[::a/,::b/]`, `::fichier`, `:exclude[…]` dans une composition | plusieurs dossiers, un fichier, un sous-dossier retiré | 02 |
| `:~(history="no-splice")[:rev(<G:F,_:F')]` | coupure dans le temps, avance rapide, push | 06, 07 |
| `:rev(<G:empty,_:F)` | période sans accès ; seule la dernière période écrite | 13 |
| `:exclude[::d]` seul, ou avec plusieurs chemins | « tout sauf » ; un nouveau dossier à la racine apparaît sans changer le filtre ; un voisin au nom proche (`d-publique/`) reste visible | 14, 17, 20 |
| `:rev(<G:exclude[::d],_:nop)` | « tout sauf » avec coupure dans le temps ; avance rapide et push | 14, 20 |
| `:[::a/,::d/ouvert/]`, `:exclude[:[::d]:exclude[::d/ouvert/]]` | dossier ouvert dans un dossier fermé | 15, 20 |
| `:[::d/]:exclude[:[::d/s]:exclude[::d/s/t/]]` | exclusion puis ré-inclusion imbriquée | 15, 20 |
| `<dépôt>.git@refs/heads/main<filtre>.git` | lecture limitée à `HEAD` et `refs/heads/main` (un objet d'une autre branche est refusé) ; **ne limite pas l'écriture** : un push vers une autre branche est accepté | 16 |
| `<dépôt>.git@<commit amont de 40 caractères><filtre>.git` | vue d'un commit amont précis, même si `main` a avancé, aussi avec `:rev` (mêmes identifiants que la vue non épinglée) ; annonce `HEAD` et `refs/heads/_<commit>` ; un push vers `refs/heads/main` par cette adresse est accepté si `main` est encore ce commit, refusé sinon ; un push vers `refs/heads/_<commit>` est refusé. Identifiant abrégé : HTTP 400 ; inconnu : HTTP 500 ; ne se combine pas avec `@refs/heads/main` | 18, 20 |

**Un chemin caché s'écrit sans barre finale, un chemin visible avec** (`:exclude[::rh/direction]`, `:[::rh/]:exclude[::rh/direction]`, `:exclude[:[::rh]:exclude[::rh/public/]]`). Avec ou sans barre finale, la vue et ses identifiants de commit sont les mêmes (scénario 20). Mais josh accepte un **fichier** poussé au nom d'un dossier et remplace par ce fichier le dossier entier dans le dépôt amont, contenu caché compris, dans deux cas : le dossier est retiré par une exclusion écrite avec barre finale (`:exclude[::rh/direction/]`, scénario 17 ; `:exclude[:[::rh/]:exclude[::rh/public/]]`, forme du scénario 15, scénario 20), ou il est inclus sans barre finale autour d'une exclusion (`:[::rh]:exclude[::rh/direction]`, scénario 20). Avec la règle ci-dessus, le même push est sans effet sur le contenu caché (scénarios 17, 20). La passerelle refuse de toute façon un tel fichier avant josh (capacité `controle-push`, exigence « Chemins proches d'un chemin du dépôt refusés »).

**Adresse servie par la passerelle** : toujours l'adresse épinglée sur la tête H du calcul (D20), en lecture comme en écriture. Elle n'annonce qu'une référence, ce qui limite déjà la lecture à un commit de `main` ; la forme `@refs/heads/main` n'est donc pas utilisée (les deux ne se combinent pas : `@<commit>@refs/heads/main` et `@refs/heads/main@<commit>` sont refusés, scénario 20). Avec un filtre coupé dans le temps (`:rev`), elle donne les mêmes identifiants que la vue non épinglée, un clone existant avance en rapide vers une vue épinglée plus récente, et la garde au push tient (scénario 20). Le nom annoncé `refs/heads/_<H>` n'accepte aucun push : l'écriture vise `refs/heads/main`.

**Formes interdites** : `:pin` ; `:rev` placé dans une composition (refusé par josh, scénario 06) ; `:rev` sans `history="no-splice"` (l'historique antérieur fuit, scénario 13) ; `<=G` (refusé par josh) ; deux-points doublés devant une composition, `::[]` (refusé, scénario 13 ; `empty`, `:empty`, `[]` et `exclude[:/]` sont équivalents, la forme retenue est `empty`) ; une exclusion suivie d'une inclusion en chaîne, qui ne rouvre rien (scénario 15) ; écrire toutes les périodes d'accès dans `:rev` (les anciennes restent visibles, scénario 13) ; un chemin caché écrit avec barre finale, ou une inclusion sans barre finale autour d'une exclusion (scénarios 17, 20) ; l'adresse sans épinglage, qui sert toutes les branches (scénario 16).

**À prouver** : ré-inclusion sur plus de deux niveaux, et l'algorithme complet sur les cas du tableau suivant (tâche 2.5).

### Cas de la règle de visibilité

| Cas | Effet pour claire (lit `rh/`, jamais `rh/direction/`) |
|---|---|
| `rh/direction/` supprimé au commit S | rien de `rh/direction/`, dans aucun commit |
| `rh/direction/.permissions` supprimé au commit S | `rh/direction/` visible à partir de S, état à S |
| `rh/direction/` renommé `rh/comite/` avec son `.permissions` | ni l'un ni l'autre, dans aucun commit |
| `inherit: false` → `true` au commit O | `rh/direction/` visible à partir de O, état à O |
| carole : octroi G1, retrait R, octroi G2 | pour carole : visible à partir de G2 seulement ; un clone fait entre G1 et R ne peut plus avancer en rapide |

### Limites connues

- **Commit mixte fait hors passerelle** : son message est visible de tous les lecteurs de chacun de ses chemins (scénario 03).
- **Restreindre un dossier ne cache pas les messages passés** : un commit ancien qui touchait le dossier restreint et un dossier encore lisible reste visible, avec son message, dans la vue des anciens lecteurs.
- **Déplacer un fichier vers un dossier fermé** ne cache pas ses anciennes versions, qui restent à leur ancien chemin dans la vue de leurs lecteurs. Le déplacement doit en outre se faire en deux commits (suppression, puis ajout) : en un seul, le contrôle des mêmes lecteurs le refuse. Conduite à tenir : placer un contenu confidentiel dans un dossier fermé dès sa création ; sinon considérer qu'il est connu des anciens lecteurs.
- **Nom caché devinable par qui écrit dans le dossier** : claire, `write` sur `rh/`, voit son push de `rh/direction/x.md` refusé et celui de `rh/zzz/x.md` accepté ; elle sait donc que `rh/direction` existe. Elle peut même tester sans rien écrire, en ajoutant au push un chemin refusé à coup sûr. C'est inhérent au contrôle des écritures ; le message, lui, ne dit ni le rôle ni si le chemin existe.
- **Clone qui échoue sur un dépôt très actif** : si `main` change entre deux requêtes d'un même clone, le clone est refusé et doit être relancé (section 3).
- **Taille du filtre** : aucun plafond fixe de dossiers à droits propres ni de périodes (D26). Le plafond technique de josh-proxy reste à mesurer (tâche 6.7) et sera consigné ici ; au-delà, la vue de l'identité concernée est indisponible (HTTP 503), jamais élargie.
- **Fichier de plus de 100 Mio** : impossible à stocker, comme sur GitHub sans Git LFS (D26).
- **Nombre d'agents** : la table des agents tient dans un seul fichier de 64 Kio au plus (D27), donc de l'ordre de 800 à 1 000 agents au plus ; au-delà, il faudra une évolution du format (hors MVP).
- **Restreindre un dossier ouvert à `@all`** réécrit l'historique dans le clone de chaque personne qui le lisait (mise à jour forcée).
- **Groupe inconnu** : le refus `groupe inconnu « x »` permet à un admin de dossier de tester l'existence d'un groupe. Sans effet pour un humain, qui lit `.org/` ; un agent admin d'un dossier pourrait l'utiliser.
- **Clone partiel et clone superficiel** (scénario 12) : `git clone --filter=blob:none` (ne télécharger les contenus qu'à la demande) n'est pas pris en charge, le serveur l'ignore et fait un clone complet de la vue ; `git clone --depth=1` (seulement le dernier commit) fonctionne.

## 8. Ensemble des lecteurs (contrôle des commits mixtes)

Définition normative : capacité `resolution-droits`, exigence « Ensemble des lecteurs d'un chemin ». Pour un chemin P, c'est le couple (A, S) : A est vrai si `@all` donne au moins `read` sur P par la chaîne d'héritage effective ; S est l'ensemble des identifiants qui ont au moins `read` sur P (membres des groupes, identifiants cités, super-admins), réduit aux seuls agents quand A est vrai. Deux chemins ont les mêmes lecteurs si leurs couples sont égaux. Pour `.org/`, A est vrai et S est vide.

Le contrôle du push le calcule dans l'état des droits produit par le commit contrôlé, puisque c'est cet état qui décide, avec les suivants, qui voit le commit (section 7). Dans `brain/` migré : `dev/`, `rh/` et `.org/` ont (vrai, {}) ; `company-brain/` a (vrai, {agent-brain}) ; `rh/direction/` a (faux, {antoine, carole, etienne}).

## 9. Les 7 contrôles de `docs/permissions-spec.md`

| N° | Contrôle existant | Au MVP | Détail |
|---|---|---|---|
| 1 | Rôle par chemin (avec diff sémantique de `.permissions`, règles `.org/`) | **modifié** | sans `files:`, plus de diff sémantique : tout changement de `D/.permissions` exige `admin` sur D ; `.org/` modifiable par les seuls super-admins |
| 2 | Anti-effacement de contenu caché (refus 403) | **remplacé** | josh-proxy préserve le contenu caché quand on supprime un dossier visible (scénario 05) ; écrire hors vue est refusé explicitement (`non-autorise`) |
| 3 | Refus du push direct si `push_mode: pr` | **reporté** (phase 2) | la clé `push_mode` est refusée dès la validation |
| 4 | Validation syntaxique et sémantique, auto-exclusion | **dans le MVP, modifié** | format plus strict ; seule l'auto-exclusion de `.org/admins.yaml` reste (décision n°4) |
| 5 | Frontière de confidentialité des messages (commits mixtes) | **dans le MVP, modifié** | par ensemble des lecteurs (section 8), sans « flag » de contournement, qui n'a jamais été défini |
| 6 | Filtre imposé par le serveur | **dans le MVP** | adresse unique, 404 pour toute syntaxe de filtre ; josh-proxy jamais exposé |
| 7 | Pas d'entrée `files:` orpheline | **sans objet** | `files:` refusé |

Contrôles ajoutés : branche `main` seule, avance rapide, historique linéaire, écriture sur la tête contrôlée (adresse épinglée), options de push refusées, refus unique `non-autorise` et un seul motif par chemin, chemins piégés (nom d'un chemin caché, casse, forme Unicode, liens symboliques, sous-modules), taille d'un fichier et d'un push aux seuils de GitHub (D26), taille d'un fichier de droits limitée à 64 Kio (D27), tout ou rien, refus explicite du dépôt amont, résultat relu dans le dépôt amont.

## 10. Prérequis de déploiement

Ces points ne dépendent pas du produit ; sans eux, ses garanties ne tiennent pas.

1. **Accès direct au dépôt amont** limité aux super-admins et au jeton de service. Aucune application tierce (intégration GitHub, robot) n'y écrit. Tout commit fait hors passerelle échappe aux contrôles du push : commit mixte, fusion, fichier de droits invalide.
2. **Règle GitHub « historique linéaire »** activée sur `main` (GitHub refuse alors les commits de fusion).
3. **Jeton de service** limité au seul dépôt amont, en lecture et écriture.
4. **Client OAuth web Google** (application déclarée chez Google pour la connexion) avec l'adresse de retour `PUBLIC_URL/auth/callback`.
5. **Comptes de service des agents** : dans un projet Google Cloud de l'entreprise, sans clé exportée, avec une liste nominative des personnes et services autorisés à les utiliser (quiconque peut obtenir un jeton pour le compte devient l'agent, D7) ; jeton demandé avec l'email inclus (capacité `identite`).
6. **Aucun cache partagé** (proxy d'entreprise, réseau de diffusion) entre les clients et la passerelle qui ignorerait `Cache-Control: no-store, private`.
7. **Mémoire et dossier temporaire de l'instance** dimensionnés pour recevoir un push de 2 Gio, limite de GitHub (D26) : la passerelle reçoit tout push dans un dépôt temporaire avant de le contrôler, et sur Cloud Run ce dossier consomme la mémoire de l'instance. Valeur à fixer après mesure (tâche 7.7).

## 11. Écarts avec les documents existants

- **`docs/permissions-spec.md`** : `files:`, `push_mode` et `history_on_grant` refusés quelle que soit leur valeur ; `.permissions` en `version: 2` seulement ; principaux en minuscules ; `@all` intégré et `all.yaml` refusé ; nouveau `.org/agents.yaml` ; `.org/` modifiable par les seuls super-admins et clé `owners` des groupes refusée (contre §2, qui donne aux propriétaires la gestion de leurs membres) ; un agent n'est membre d'aucun groupe ; visibilité de `.org/` fixée ; visibilité définie commit par commit ; contrôles revus (section 9) ; refus de push rendus dans le protocole Git (`remote: git-acl: refusé : …`) et non en HTTP 403, avec un seul code pour toute écriture non autorisée ; garde-fou n°4 assoupli (décision n°4).
- **`docs/permissions.schema.json`** : accepte majuscules, `version: 1`, `files`, `push_mode`, `history_on_grant`, `owners` ; le MVP en est un sous-ensemble strict. Vérifier `brain/` migré contre lui est une tâche (10.2), pas une exigence.
- **`docs/architecture.md`** : josh-proxy en processus local au lieu de `josh-core` embarqué ; la syntaxe `:rev(<=M2:empty)[::bob.md]` est refusée par josh, la forme retenue est celle de la section 7 ; `:rev` ne peut pas être dans une composition ; plus de front-end web embarqué au MVP ; la passerelle filtre elle-même la liste des références.
- **`docs/protocol.md`** : `--filter=blob:none` n'est pas pris en charge (le serveur l'ignore) ; pas de relance automatique du push ; pas de branches distantes `feat/bob` ni de projection de branches ; la purge « déclenchée sur signal serveur » est impossible, seule la documentation de la commande de purge est livrée ; le volume d'un fetch après révocation n'est mesuré que sur un petit dépôt (4 objets) ; après un nouvel octroi, un clone d'une période antérieure doit être refait.
- **Limites chiffrées** : les seuils de `docs/roadmap.md`, `docs/architecture.md` et `README.md` (dépôt visé < 200 Mo, cache persistant au-delà d'environ 1 Go ou 20 000 commits, délais de démarrage) sont des hypothèses de performance à mesurer, pas des limites imposées ; les seules limites imposées aux utilisateurs sont celles de GitHub (D26), plus 64 Kio par fichier de droits (D27).
- **`docs/roadmap.md`** : `explain`, écran admin et `files:` sortent de la phase 1 ; 6 variables obligatoires et 2 facultatives au lieu de 5 ; renommage des variables (`GITHUB_REPO` → `UPSTREAM_REPO_URL`, `GITHUB_TOKEN` → `UPSTREAM_TOKEN`, `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` → `OIDC_CLIENT_ID` / `OIDC_CLIENT_SECRET`) ; **critère Go / No-Go assoupli** : les tests 2 (démarrage à froid sur Cloud Run) et 3 (concurrence) ne bloquent plus le MVP, la condition devient la tâche 1.
- **`README.md`** : mêmes points (variables, `josh-core`, `--filter=blob:none`, interface web).
- **`brain/company-brain/SKILL.md`** : cite `rh/grille-salaires.md` et `push_mode: pr` ; mis à jour avec la migration de `brain/`.
- **`tests/idp/`** : le banc configure les destinataires par `OIDC_AUDIENCES` (avec un client « ligne de commande » `gitacl-cli`), les agents par `OIDC_SERVICE_ACCOUNTS`, et la tolérance d'horloge par variable ; le MVP fixe les destinataires à `OIDC_CLIENT_ID` + `PUBLIC_URL`, lit les agents dans `.org/agents.yaml` et fixe les durées. Le banc devra suivre (tâche 5.6).

## 12. Questions pour la réunion

Ce qui est une mesure ou une preuve à faire n'est pas une question : c'est dans `tasks.md` (montage du push : tâche 1 ; coût d'un push et démarrage à froid : 1.6 et 8.7 ; taille de filtre acceptée par josh : 6.7 ; mémoire d'un push de 2 Gio : 7.7 ; pushs simultanés : 7.5 ; clones qui échouent sur un dépôt très actif : 6.6 ; commits signés : 2.8 ; montée de version de josh : 2.9).

### À trancher en réunion

| # | Question | Option A | Option B | Recommandation |
|---|---|---|---|---|
| T1 | Coupure dans le temps à l'octroi | la garder : un nouveau lecteur ne voit rien d'antérieur à son droit. Conséquence : environ la moitié de la complexité du MVP (périodes, historique linéaire imposé, états invalides, historique réécrit chez les lecteurs quand on restreint) | « donner un droit montre tout l'historique » du dossier. Conséquence : MVP nettement plus simple, mais tout ce qui a été écrit avant l'octroi devient lisible | **A** : c'est la promesse centrale, et elle est prouvée faisable (scénarios 06, 07, 13, 14, 20). B reste le premier levier si le MVP doit rétrécir |
| T2 | Langage de la passerelle | Rust. Conséquence : binaire unique, voie ouverte vers `josh-core` (la bibliothèque de josh), déjà inscrit dans `brain/dev/choix-tech.md` | Go ou Node. Conséquence : plus rapide à écrire (Node a servi au banc d'identité), mais `josh-core` exigerait plus tard une réécriture | **A**, Rust |
| T3 | État des droits invalide au milieu de l'historique (fichier cassé sur GitHub puis corrigé) | « transparent » : on y garde les droits des états valides qui l'entourent (D12). Conséquence : une faute corrigée ne coupe l'accès de personne | « aucun droit » pendant cet état. Conséquence : plus simple à coder, mais une faute corrigée réécrit l'historique chez tous les lecteurs | **A** |
| T4 | Groupe `@all` | intégré : toute personne du domaine, sans fichier (D6). Conséquence : un nouvel arrivant voit tout l'historique des dossiers ouverts à tous | fichier `.org/groups/all.yaml` tenu à la main. Conséquence : liste en double de Google Workspace ; un arrivant oublié ne voit rien | **A** ; pour un historique coupé, utiliser un groupe explicite |
| T6 | Dépôt amont réel du premier déploiement | migrer un dépôt existant. Conséquence : son historique antérieur à la migration est invisible pour tous (D12), `.org/` compris | partir d'un dépôt neuf au lancement. Conséquence : rien d'invisible ni de trompeur ; l'ancien dépôt reste archivé à part | **désigner le dépôt en réunion** ; B si l'historique ancien n'apporte rien, puisqu'il serait invisible de toute façon. `brain/` n'est qu'un jeu de données d'exemple rangé dans ce dépôt |
| T7 | `web/` (application Next.js publiée sur Vercel), `site/` et `examples/` | supprimer `web/` et retirer ou protéger son déploiement public, supprimer `examples/company-repo/`, mettre `site/` à jour ou le supprimer (décisions n°6 et 7, option A) | garder `web/` comme second service. Conséquence : deux déploiements, et une interface qui décrit un format différent du MVP | **A** ; le sort du déploiement Vercel est une décision d'Antoine |

La question T5 (limites chiffrées) est tranchée : limites calquées sur celles de GitHub, décision D26 ; les numéros T6 et T7 sont gardés pour ne pas casser les renvois.

### À acter sans débat

- **Propriétaires de groupe retirés** : seuls les super-admins modifient `.org/` (D8) ; à réintroduire en phase 2 s'ils deviennent un goulot.
- **Agents** : préfixe `agent-`, jamais dans `@all` ni dans un groupe, droits donnés par leur identifiant (D7).
- **Restreindre un dossier ouvert** réécrit l'historique chez ses lecteurs : documenté, avec le conseil de fermer un dossier dès sa création.
- **Auteur d'un commit** non comparé à la personne qui pousse : le journal fait foi.
- **Commits signés** : rien n'est garanti au MVP (tâche 2.8).
- **Email réattribué après un départ** : retirer la personne de `.org/` à son départ ; ensuite, table identifiant ↔ identifiant Google permanent.
- **Identités externes ou second domaine** : reportés à un format `version: 3`.
- **Pas de relance automatique** d'un push refusé pour cause de concurrence (D13).
- **Montée de version de josh-proxy** seulement après un passage vert du banc strict (tâche 2.9).
- **Go MVP sous condition de la tâche 1** (décision n°8).

## 13. Traçabilité

« À écrire » : aucun test existant ne couvre l'exigence. `p0-NN` renvoie à `tests/phase0/scenarios/NN-…` (20 scénarios) ; `idp n` aux cas de `tests/idp/cases.mjs`. **josh** : ce que le scénario prouve sur josh-proxy seul, sans passerelle (c'est soit le moyen que la passerelle utilisera, soit la faille qu'elle doit fermer). **passerelle** : ce qui reste à construire et à tester dans la passerelle ; tant que ce test n'existe pas, l'exigence n'est pas prouvée.

| Capacité | Exigence | Test existant |
|---|---|---|
| format-permissions | Fichiers de droits reconnus ; Règles YAML communes ; Taille d'un fichier de droits limitée ; Types stricts ; Champs d'un fichier .permissions ; Clés non prises en charge au MVP ; Principaux et rôles ; Groupe intégré @all ; Fichier .org/admins.yaml ; Fichiers de groupe ; Fichier .org/agents.yaml | à écrire (tests unitaires du validateur) |
| format-permissions | Fichiers de droits invalides à la tête de main | à écrire (bout en bout) |
| resolution-droits | Algorithme de résolution ; Ordre des rôles et rôle le plus fort ; Aucun accès par défaut ; Coupure de l'héritage ; Appartenance aux groupes ; Super-admins ; Droits sur les fichiers .permissions ; Droits sur .org ; Dossier sans admin local ; Ensemble des lecteurs d'un chemin | à écrire (tests unitaires sur `brain/` migré) |
| resolution-droits | Un seul état de référence par requête ; Cache de droits indexé par la tête | à écrire (bout en bout ; fréquence des échecs : tâche 6.6) |
| identite | Seule preuve d'identité acceptée | à écrire (jeton d'accès) |
| identite | Contrôle de l'émetteur | idp 24, 25 ; émetteur injoignable : à écrire |
| identite | Clés publiques du fournisseur | idp 16, 21, 22 |
| identite | Algorithme et signature | idp 17, 18, 19, 23 |
| identite | Émetteur et destinataire du jeton | idp 11, 12, 13 |
| identite | Dates du jeton | idp 8, 9, 10, 28 |
| identite | Nonce de la connexion navigateur | idp 14 |
| identite | Email présent et vérifié | idp 5, 6 ; email en majuscules mis en minuscules : à écrire (tâche 5.6) |
| identite | Reconnaissance d'un agent | idp 4, 15, 20, 27 (table lue dans une variable, à adapter à `.org/agents.yaml`) ; compte personnel déclaré : à écrire |
| identite | Jeton d'un agent | à écrire (faux fournisseur seulement) |
| identite | Reconnaissance d'une personne | idp 1, 3, 7 ; idp 2 à adapter (il passe par le second client `gitacl-cli`, que le MVP n'accepte plus, tâche 5.6) ; préfixe `agent-` : à écrire |
| identite | Jeton présenté par git | idp 27 à 29 ; idp 26 à adapter (client `gitacl-cli`, tâche 5.6) |
| identite | Page de connexion | idp 1 (parcours côté fournisseur) ; page : à écrire |
| identite | Cookie de connexion | à écrire |
| identite | Jeton non révocable et renouvellement manuel | à écrire |
| vue-filtree | Adresse unique du dépôt | p0-10 (filtre dans l'adresse refusé par la passerelle de démonstration) ; LFS : à écrire |
| vue-filtree | Branche main seule | josh : p0-16 (toutes les branches et étiquettes servies à travers une vue ; fuite d'une branche non fusionnée malgré la coupure ; `@refs/heads/main` limite la lecture), p0-18 (l'adresse épinglée n'annonce qu'une référence) ; passerelle : liste des références et refus d'une autre référence, à écrire |
| vue-filtree | Règle de visibilité | p0-06 (octroi), p0-13 (dernière période seulement), filtres écrits à la main ; calcul automatique et cas suppression, renommage, ouverture : à écrire (tâche 2.5) |
| vue-filtree | Contenu de la vue | p0-01, p0-02, p0-03, p0-14, p0-15, p0-17, p0-20 (chemin caché sans barre finale : mêmes vues et mêmes identifiants) |
| vue-filtree | Commit mixte visible en entier | p0-03 (observation) |
| vue-filtree | Vue servie cohérente avec le calcul des droits | josh : p0-18 (vue d'un commit amont précis par l'adresse épinglée, même si `main` a avancé), p0-20 (avec coupure dans le temps : mêmes identifiants, avance rapide) ; passerelle : relais par l'adresse épinglée, à écrire (tâches 1.2, 1.5) |
| vue-filtree | Aucun objet obtenu par son identifiant | p0-12 |
| vue-filtree | États des droits invalides dans l'historique | à écrire |
| vue-filtree | Avance rapide à l'octroi | p0-06, p0-14 |
| vue-filtree | Révocation | p0-08 ; restriction d'un dossier ouvert à `@all` : à écrire |
| vue-filtree | Nouvel octroi après une révocation | p0-13 (clone d'une période antérieure refusé, « Diverging branches ») |
| vue-filtree | Limite de la révocation sur le poste client | p0-08 (observation) |
| vue-filtree | Déplacement vers un dossier fermé | à écrire |
| vue-filtree | Historique linéaire exigé pour la coupure | p0-06 (constat de la fuite) ; refus 503 : à écrire |
| vue-filtree | Identifiants de commit stables | p0-09 |
| vue-filtree | Vue vide | p0-13 (josh sert un dépôt vide, d'où le refus par la passerelle) ; refus 403 : à écrire |
| vue-filtree | Vue impossible à calculer ou à servir | à écrire (plafond technique de josh : tâche 6.7) |
| controle-push | Contrôle avant écriture | josh : p0-04, p0-07 (push à travers une vue) ; passerelle : montage, à écrire (tâche 1) |
| controle-push | Options de push refusées | josh : p0-18 (`-o force` efface un commit caché, ou remplace tout l'historique avec un commit sans parent ; options annoncées à tout client), p0-16 (`-o base=main` crée une branche) ; passerelle : refus, à écrire |
| controle-push | Écriture sur la tête contrôlée | josh : p0-18 (push par l'adresse épinglée accepté si `main` n'a pas bougé, refusé s'il a avancé d'un commit visible ou caché), p0-20 (même garde avec coupure dans le temps) ; passerelle : transmission par l'adresse épinglée, à écrire (tâches 1.2, 1.4) |
| controle-push | Avance rapide uniquement | josh : p0-04, p0-18 (sans épinglage, un commit caché arrivé entre-temps devient le parent) ; passerelle : refus, à écrire |
| controle-push | Branche main seule | josh : p0-16 (push vers une autre branche accepté, même par `@refs/heads/main` ; étiquette refusée) ; passerelle : refus `branche`, à écrire |
| controle-push | Refus unique des écritures non autorisées ; Contenu caché préservé | josh : p0-05 (écriture hors vue ignorée, contenu caché préservé) ; passerelle : refus explicite, à écrire |
| controle-push | Chemins proches d'un chemin du dépôt refusés | josh : p0-17 (fichier au nom d'un dossier caché qui l'écrase avec `:exclude[::d/]`, ignoré avec `:exclude[::d]` ; casse : dossier distinct) ; passerelle : refus, à écrire |
| controle-push | Noms ambigus, liens symboliques et sous-modules refusés | josh : p0-17 (lien symbolique transmis tel quel ; sous-module ignoré en silence, `.gitmodules` transmis) ; passerelle : refus, à écrire |
| controle-push | Résultat du push relu dans le dépôt amont | josh : p0-19 (push déclaré en échec pourtant écrit) ; passerelle : relecture de la tête, à écrire |
| controle-push | Variantes de casse d'un chemin existant refusées | josh : p0-17 (casse : dossier distinct) ; passerelle : refus, à écrire |
| controle-push | Tout ou rien ; Un seul motif par chemin ; Dépôt temporaire isolé ; Historique linéaire ; Droits requis pour écrire ; Nom caché devinable par qui écrit dans le dossier ; Validation des fichiers de droits modifiés ; Mêmes lecteurs pour tous les chemins d'un commit ; Motif des lecteurs différents sans fuite ; Refus du dépôt amont ; Messages sans fuite ; Taille d'un fichier limitée comme sur GitHub ; Taille d'un push limitée comme sur GitHub ; Gros fichiers et Git LFS non pris en charge ; Auteurs non contrôlés | à écrire (seuils réels de GitHub : tâche 7.8) |
| image-deployable | josh-proxy durci | josh : p0-12 (configuration du banc) ; dans l'image : à écrire |
| image-deployable | Entretien du dépôt interne de josh | josh : p0-19 (échec au 17e push, à 34 paquets ; regroupement à chaud vérifié, mêmes identifiants ; `repack -a -d` sans `--cruft` corrompt) ; passerelle : entretien automatique et plus de 40 pushs de suite sur une instance, à écrire (tâche 8.5) |
| image-deployable | Regroupement jamais simultané d'un push | josh : p0-19 (regroupement à chaud pendant des clones seulement) ; pendant des pushs : à écrire (tâche 7.5) |
| image-deployable | Aucun état durable | p0-09, p0-11 (josh seul) ; avec la passerelle : à écrire |
| image-deployable | Jeton amont confiné | p0-10 (passerelle de démonstration) ; à écrire pour la vraie passerelle |
| image-deployable | Contenu de l'image ; Processus non privilégié ; Un seul port exposé ; Variables obligatoires ; Variables facultatives ; Erreur de configuration contre panne de réseau ; Point de contrôle de vie ; Point de contrôle de disponibilité ; Adresses servies ; Aucune mise en cache des réponses ; Journal minimal | à écrire |

## 14. Risques

| Risque | Effet | Parade |
|---|---|---|
| Le montage du push ne fonctionne pas comme prévu | tout le contrôle d'écriture est à revoir | tâche 1 en premier ; repli : la passerelle écrit elle-même dans GitHub |
| Lier la vue servie et l'écriture au commit de tête contrôlé | un droit retiré ou un dossier fermé entre le calcul et l'opération passerait avec les droits d'avant | **moyen trouvé** dans josh : l'adresse épinglée sur H sert la vue de H et refuse un push si `main` a bougé (scénario 18, D20), aussi à travers une vue coupée dans le temps (scénario 20). Reste le montage dans la passerelle (tâche 1) |
| Accumulation des fichiers de paquet dans josh (32 au plus) | tout push échoue sur une instance au 17e push après un démarrage à vide ; les lectures continuent | regroupement à chaud par la passerelle avec la commande vérifiée (section 3, scénario 19) ; jamais `git repack -a -d` sans `--cruft` ; test de plus de 40 pushs de suite |
| josh sert toutes les branches et étiquettes, et une branche non fusionnée échappe à la coupure dans le temps (scénario 16) | fuite de contenu caché et de contenu antérieur à un octroi | adresse épinglée (une seule référence servie) ; liste des références construite par la passerelle |
| josh accepte un push vers une autre branche, même par une adresse limitée à `main` (scénario 16) | écriture non contrôlée dans le dépôt amont | refus `branche` par la passerelle ; seule `refs/heads/main` est transmise |
| josh exécute les options de push du client : `-o force` efface des commits cachés ou tout l'historique (scénario 18) ; `-o base` crée une branche (scénario 16) | réécriture de l'historique du dépôt amont, perte de contenu caché | aucune option de push transmise ; un push qui en porte est refusé (D21) |
| Un fichier poussé au nom d'un dossier l'écrase avec son contenu caché quand le chemin caché porte une barre finale ou que l'inclusion autour d'une exclusion n'en porte pas (scénarios 17, 20) | perte de contenu caché dans le dépôt amont | refus par la passerelle ; chemin caché sans barre finale, chemin visible avec (D23) |
| Un push déclaré en échec par josh est pourtant écrit (scénario 19) | la personne croit son push perdu et le refait, ou croit refusé un changement publié | résultat déterminé en relisant la tête amont (D22) |
| Écriture directe sur GitHub (super-admins, intégrations) | contourne tous les contrôles : commits mixtes, fusions, fichiers invalides | prérequis de déploiement (section 10) ; fichier invalide à la tête → 503 jusqu'à correction |
| Contenu déjà cloné après révocation | reste sur le poste | documenté ; bacs à sable jetables pour les agents |
| Message d'un commit mixte fait hors passerelle | visible par tous les lecteurs de chaque chemin | documenté ; contrôle au push pour tout ce qui passe par la passerelle |
| La chaîne de filtre grossit avec les octrois | opérations plus lentes pour une personne qui a reçu beaucoup de droits successifs ; au-delà de ce que josh accepte, vue indisponible (503) pour elle | aucun plafond fixe (D26) ; mesure (tâche 6.7) ; alerte dans le journal au-delà d'un seuil ; `josh-core` ensuite |
| Sans plafond, un admin de dossier fait grossir le filtre de toutes les personnes en créant beaucoup de dossiers à droits propres, qui comptent pour tout l'historique | lectures plus lentes pour tous, voire vue indisponible (503) | mesure du plafond technique de josh (tâche 6.7) ; surveillance du nombre de dossiers à droits propres et de la longueur des filtres ; alerte dans le journal au-delà d'un seuil, sans refus |
| Push de près de 2 Gio (limite de GitHub) reçu dans `/tmp`, en mémoire sur Cloud Run | instance saturée, pushs ou lectures simultanés en échec | aucun octet stocké au-delà de 2 Gio ; mémoire et dossier temporaire dimensionnés (prérequis n° 7, tâche 7.7) ; refus le plus tôt possible pendant la réception (objectif, section 3) |
| Jeton d'identité d'une heure | friction (reconnexion toutes les heures) | page de connexion au MVP ; assistant d'identifiants juste après |
| Jeton de service avec écriture sur tout le dépôt | une instance compromise peut tout lire et écrire | droits minimaux (un seul dépôt), jamais journalisé ni transmis, josh-proxy jamais exposé |
| Changement de comportement de josh-proxy à une montée de version | fuite ou panne silencieuse | version épinglée par digest ; banc rejoué avec `STRICT_OBSERVATIONS=1` avant toute montée |
| Performances sur Cloud Run non mesurées | démarrage à froid ou push trop lents | mesure dédiée (tâche 8.7) ; seuils de `docs/roadmap.md` |
| Email réattribué | la nouvelle personne hérite des droits | retirer de `.org/` au départ ; table `sub` ensuite |
| Faute de frappe dans `.org/admins.yaml` | plus aucun super-admin réel | correction directe sur GitHub par un propriétaire du dépôt GitHub |
