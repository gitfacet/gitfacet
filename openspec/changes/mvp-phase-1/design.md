# Conception — MVP phase 1 de git-acl

Les exigences normatives sont dans `specs/*/spec.md`. Ce document explique les choix, rattache chacun aux décisions ouvertes de `docs/decisions-a-trancher.md`, et liste ce qui reste à prouver.

Vocabulaire utilisé ici : le **dépôt amont** est le dépôt GitHub qui fait foi. **josh-proxy** est le serveur du projet josh (https://github.com/josh-project/josh) qui calcule à la volée une version filtrée d'un dépôt Git ; `josh-core` est la bibliothèque qui contient ce calcul. Un **filtre** est l'expression qui dit à josh quoi garder. La **vue** d'une identité est le dépôt filtré qu'elle reçoit. L'**état des droits** d'un commit est le contenu de ses fichiers de droits (`.org/` et les `.permissions`). Un **dossier fermé** est un dossier dont le `.permissions` contient `inherit: false`. Une **opération Git** est un `clone`, `fetch` ou `push` complet. Le **jeton de service** (ou jeton amont) est le jeton qui donne à la passerelle l'accès au dépôt GitHub. La **brique d'identité** est la partie de la passerelle qui dit qui a fait une requête, à partir du jeton reçu de `git` ; un **fournisseur** en est une implémentation, choisie par configuration : `oidc`, où le jeton est un **jeton d'identité** (preuve signée par Google de qui est la personne), et `dev`, où le jeton est simplement l'identifiant (capacité `identite`, section 3). Le **cœur** est tout le reste de la passerelle : droits, vue filtrée, contrôle du push. La **CLI** (*command-line interface*) est l'outil en ligne de commande du poste de la personne. **MVP** : produit minimum utilisable. Cloud Run et Fly sont des plateformes qui hébergent des conteneurs et les arrêtent quand ils ne servent pas. Le **digest** d'une image est son empreinte, qui désigne une version exacte. Codes HTTP cités : 401 non authentifié, 403 interdit, 404 introuvable, 503 service indisponible.

## 1. Contexte

- La conception (`README.md`, `docs/`) vise trois phases : partage par dossier et par fichier, demandes de fusion, gros fichiers. Elle repose sur `josh-core` embarqué et sur une syntaxe de filtre jamais essayée.
- Le banc `tests/phase0/` (josh-proxy `r26.08.28`, 22 scénarios) a établi ce que josh fait vraiment : syntaxe de filtre réelle, fuite d'objets cachés dans la version livrée, push hors vue ignoré en silence, limites (commit mixte, historique non linéaire, révocation). Les scénarios 16 à 22 ont ajouté :
  - **16** : josh annonce et sert à travers une vue **toutes** les branches et étiquettes ; une branche créée avant une coupure dans le temps et non fusionnée y échappe (fuite) ; l'adresse `…@refs/heads/main…` limite la lecture à `main` mais pas l'écriture ; un push vers une autre branche est accepté.
  - **17** : avec une exclusion écrite avec barre finale (`:exclude[::rh/direction/]`), un fichier poussé nommé `rh/direction` **écrase le dossier caché** dans le dépôt amont ; sans barre finale, même vue et push ignoré ; casse différente : dossier distinct ; lien symbolique transmis ; sous-module ignoré en silence.
  - **18** : l'adresse épinglée `…@<commit amont de 40 caractères>…` sert la vue d'un commit précis, et un push par cette adresse est refusé si `main` a bougé ; c'est le moyen de lier lecture et écriture au calcul des droits. **Faille** : l'option de push `-o force` force l'écriture dans le dépôt amont et efface des commits cachés.
  - **19** : au-delà de 32 fichiers de paquet, tout push échoue, **mais le push déclaré en échec est écrit** ; une commande de regroupement à chaud répare sans changer les vues.
  - **20** : les formes de 14 et 15 écrites avec les chemins cachés sans barre finale donnent les mêmes vues et les mêmes identifiants de commit, n'excluent pas un voisin au nom proche (`rh/direction-publique/`) et laissent passer les pushs ; mais un fichier poussé au nom d'un dossier écrase le contenu caché qu'il contient si ce dossier est écrit avec barre finale dans une exclusion (aussi dans les formes imbriquées de 15) ou sans barre finale dans une inclusion qui contient une exclusion. L'adresse épinglée combinée à `:rev` donne les mêmes identifiants que la vue non épinglée, avance en rapide, accepte un push si `main` n'a pas bougé et le refuse sinon.
  - **21** : un fichier déplacé par un renommage seul vers un dossier fermé, au commit C, disparaît avec toutes ses anciennes versions de la vue de qui ne lit pas la destination, avec `:rev(<C:exclude[…,::ancien/chemin],_:…)` ; un fichier recréé plus tard au même chemin reste visible ; push accepté à travers cette vue ; une copie faite avant C reçoit une mise à jour forcée ; combinaison avec un autre octroi vérifiée, **bornes dans l'ordre de l'historique sinon fuite** ; deux déplacements à deux commits ; dossier déplacé masqué fichier par fichier à partir de la sortie de la commande de détection, un fichier supprimé du dossier avant le déplacement restant visible avec son historique ; vue d'un agent composée de plusieurs dossiers avec anciens chemins masqués ; un `git mv` poussé à travers josh arrive dans le dépôt amont comme un renommage exact, sans autre changement ; une borne et une exclusion ajoutées pour une réorganisation interne à un dossier caché ne changent pas l'identifiant de tête de la vue ; la commande de détection des renommages exacts prend de l'ordre du centième de seconde (0,006 à 0,012 s mesurés) sur un dépôt de 47 Mio (environ 50 Mo) et 252 commits (ordre de grandeur, machine locale).
  - **22** : restreindre un dossier présent depuis le premier commit fait retélécharger à chaque copie existante presque toute sa nouvelle vue, autant qu'un clone neuf (43 Mio, soit environ 45 Mo, sur un dépôt de 47 Mio, soit environ 50 Mo, quand le dossier caché porte 10 % du contenu) ; réalignement et nettoyage des copies vérifiés (section 7, « Limites connues »).
- Le banc `tests/idp/` (29 cas verts) a fixé la vérification d'identité sans secret ni état ; c'est le banc du fournisseur `oidc`.
- **Échange d'architecture du 9/12/2026** (rapporté par Antoine) : trois briques, proxy, brique d'identité et CLI ; l'identité devient une brique interchangeable dès le départ, dont la première implémentation est le fournisseur `dev` (le jeton est l'identifiant) ; la première chose à construire est la CLI avec ce fournisseur (section 3, « Trois briques » ; D31 à D33 ; `tasks.md`, étape E).
- Reste à construire et à prouver : la passerelle qui reçoit le push, le contrôle, puis le transmet à josh par l'adresse épinglée (tâche 1). Sur josh seul, l'adresse épinglée fonctionne aussi à travers une vue coupée dans le temps (scénario 20).

## 2. Objectifs et non-objectifs

**Objectifs**
1. Une vue filtrée sûre en lecture : aucun objet d'un chemin caché, rien d'antérieur à l'octroi d'un droit.
2. Un push contrôlé : refus explicite, tout ou rien, avec le même code et le même message pour toute écriture non autorisée, qui ne disent ni le rôle ni si le chemin existe (limite : qui écrit dans un dossier peut tester si un nom caché y existe, section 7).
3. Un format de droits court, sans option acceptée puis ignorée.
4. Une image unique, sans état, configurable par variables d'environnement.

**Non-objectifs** : voir le tableau « Hors périmètre du MVP » de `proposal.md`. En particulier : pas de droits par fichier, pas de demandes de fusion, pas d'interface web au-delà de la page de connexion, pas de `josh-core` embarqué, pas d'effacement du contenu déjà cloné.

## 3. Architecture

### Trois briques (échange du 9/12/2026)

**Acté par l'échange du 9/12/2026** : le produit se compose de trois briques.

1. **Le proxy** : la passerelle git-acl, programme qui tourne sur le serveur de l'organisation (le conteneur de l'image), reçoit les requêtes de `git` et les relaie vers GitHub à travers josh-proxy. Langage : **Rust évoqué dans l'échange du 9/12/2026, à confirmer** (question T2, non close).
2. **La brique d'identité** : appelée par le proxy à chaque requête Git, avec le jeton reçu ; elle répond qui a fait la requête, ou refuse. Elle est interchangeable dès le départ (D31) : la version open source doit laisser le choix du fournisseur d'identité, la connexion Google pour commencer (le jeton est validé auprès de Google), Clerk (un service d'identité géré) ou d'autres, ou une vérification écrite par celui qui déploie.
3. **La CLI** : outil en ligne de commande du poste de la personne ou de l'agent, inspiré de `gh` (l'outil de GitHub) ; elle se connecte à une passerelle désignée par son domaine, puis fournit le jeton à `git`.

**Qui appelle qui** : `git`, aidé de la CLI, envoie le jeton au proxy ; le proxy fait établir l'identité par la brique d'identité, regarde dans le dépôt si cette identité a le droit (cœur), puis fait la requête à GitHub par josh-proxy. La CLI ne parle qu'à la passerelle (et, avec `oidc`, au fournisseur d'identité pour obtenir un jeton), jamais à GitHub.

**Interface de la brique — actée par l'échange du 9/12/2026** (capacité `identite`, exigences « Interface de la brique d'identité » et « Forme de l'identité rendue ») : « prends ce jeton et dis-moi qui a fait la requête ». Entrée : le jeton reçu de `git`. Sortie : une personne (identifiant), un compte d'agent (email ou identifiant `agent-…`), ou un refus, qui donne HTTP 401. Le reste du produit ne dépend que de l'identité rendue et ne lit jamais le jeton. La forme technique de l'interface n'a pas été tranchée dans l'échange : question T10 (section 12).

**Frontière entre la brique et le cœur — choix de cette proposition (D33)** :

| Brique d'identité | Cœur |
|---|---|
| lire et vérifier le jeton (pour `oidc` : contrôles 1 à 17, sauf la déclaration de l'agent) | extraire le jeton du mot de passe HTTP Basic (contrôle 18) et répondre 401 |
| rendre une personne, un compte d'agent, ou un refus | vérifier la forme de la réponse ; chercher un compte d'agent dans `.org/agents.yaml` à la tête lue par la requête (seconde moitié du contrôle 14) |
| rien sur les droits, rien sur le dépôt | `@all`, groupes, super-admins, droits, vue, contrôle du push, journal |

Raisons : `.org/agents.yaml` est dans le dépôt et se lit à la tête de chaque requête (D25) ; une brique qui ne lit pas le dépôt peut devenir plus tard un service externe (T10, option 2) sans rien recevoir d'autre que le jeton ; la même table d'agents vaut pour tous les fournisseurs. Ce qui est propre à Google (agent = compte `.gserviceaccount.com`) reste dans le fournisseur `oidc`.

**Fournisseurs du MVP** (principe de deux fournisseurs acté par l'échange du 9/12/2026 ; noms `oidc` et `dev`, variable `IDENTITY_PROVIDER` et garde-fous proposés, D32) :

- **`oidc`** (défaut) : le comportement spécifié jusqu'ici, jeton d'identité Google Workspace et 18 contrôles, page de connexion, variables `OIDC_*`, `PUBLIC_URL`, `ORG_DOMAIN`. Banc : `tests/idp/`.
- **`dev`** : la « fonction identité » de l'échange : le jeton *est* l'identifiant (`alice` à la place du jeton signé), accepté seulement s'il respecte le format des identifiants (`^[a-z0-9][a-z0-9._-]*$`) ; un jeton `agent-…` est un compte d'agent, soumis à sa déclaration dans `.org/agents.yaml` comme avec `oidc`. Sert au développement, aux démonstrations locales et à construire la CLI en premier. Variables : `UPSTREAM_REPO_URL` et `UPSTREAM_TOKEN` seulement. **Toute variable `OIDC_*` présente arrête le démarrage** avec un message clair (choix de l'orchestrateur du 9/12/2026, à signaler à Antoine) : une configuration `oidc` contient toujours `OIDC_CLIENT_ID` et `OIDC_CLIENT_SECRET`, c'est donc le garde-fou contre une configuration de production basculée sur `dev` par erreur. `PUBLIC_URL` et `ORG_DOMAIN` restent ignorées avec un avertissement : elles ne trahissent pas une configuration de production à elles seules, et le contrôle sur `OIDC_*` suffit à attraper ce cas. `ORG_DOMAIN` ne sert à rien en `dev`, et `@all` y désigne toute personne rendue par la brique. Pas de page de connexion (`GET /` et `/auth/callback` répondent 404).
- **Garde-fous de `dev`** (exigences de la capacité `identite`), car c'est un interrupteur qui permet à n'importe qui de se faire passer pour n'importe qui : jamais choisi par défaut ni par repli ; choisi seulement par la valeur exacte `IDENTITY_PROVIDER=dev` ; avertissement écrit au démarrage et champ `fournisseur` à `dev` sur chaque ligne de journal ; arrêt au démarrage si une variable `OIDC_*` est présente ; documentation qui interdit de l'exposer à un réseau non maîtrisé ou de le brancher sur un dépôt qui contient des données réelles ou sensibles (un dépôt d'essai, y compris sur GitHub, est un usage normal du développement). Proposition supplémentaire, non retenue comme exigence : question T11.

### La CLI (principe acté le 9/12/2026, périmètre proposé)

**Ce que la spécification disait déjà côté client** : aucune CLI. La personne obtient son jeton sur la page de connexion de la passerelle et le colle comme mot de passe de `git` (capacité `identite`, « Page de connexion », « Jeton présenté par git ») ; un agent obtient le sien par `gcloud` ou le serveur de métadonnées (« Jeton d'un agent ») ; l'assistant d'identifiants de git (*credential helper* : programme que `git` appelle pour obtenir nom et mot de passe au lieu de les demander) était hors MVP, « première suite » (`proposal.md`). Le banc `tests/idp/` fournit déjà le jeton à `git` par un assistant d'identifiants écrit en une ligne ; le nom `gitacl-cli` qui y apparaît est un **client OAuth** (application déclarée chez Google, de type « application de bureau »), pas une CLI, et le MVP ne l'accepte plus comme destinataire (tâche 5.6). Comme aucune exigence ne portait sur un outil client, la CLI reste décrite ici, sans exigence OpenSpec.

**Rôle** : se connecter à une passerelle désignée par son domaine, à la manière de `gh auth login --hostname`, puis fournir le jeton à `git` par le mécanisme standard d'aide aux identifiants de git, pour l'adresse de cette passerelle seulement.

**Commandes minimales proposées** (noms à confirmer) :
- `gitacl login <domaine>` : connexion ; enregistre le jeton pour ce domaine et déclare la CLI comme assistant d'identifiants de git pour `https://<domaine>` ;
- `gitacl logout <domaine>` : déconnexion ; efface le jeton enregistré ;
- `gitacl whoami <domaine>` : « qui suis-je » ; affiche l'identité connue pour ce domaine ;
- `gitacl credential get|store|erase` : appelée par `git`, jamais à la main.

**Avec `dev`**, la connexion demande l'identifiant choisi et l'enregistre simplement comme jeton ; `whoami` l'affiche. Pas d'option `--as alice` : l'échange a retenu que le jeton soit l'identifiant, côté serveur, plutôt qu'une telle option. Avantage (analyse de cette proposition) : tout le cœur passe par la même interface qu'en production.

**Avec `oidc`**, ouvert (question T12) : comment la CLI obtient un jeton (page de connexion de la passerelle et copier-coller, ou connexion navigateur menée par la CLI, qui demanderait un second destinataire accepté), comment elle le renouvelle toutes les heures, où elle le garde (fichier protégé ou trousseau du système), et si `whoami` interroge la passerelle (aucune adresse prévue pour cela au MVP) ou lit seulement le jeton enregistré.

### Un seul fournisseur OpenID Connect générique pour « sept fournisseurs » (proposé, hors MVP)

L'échange cite plusieurs fournisseurs (« on en supporte sept »). Google, Clerk, Auth0, Okta, Microsoft Entra et Keycloak publient, selon le même standard OpenID Connect, un document de découverte (`/.well-known/openid-configuration`) et des clés publiques. Un seul fournisseur `oidc` pourrait donc tous les couvrir, à condition de rendre configurable ce qui est propre à Google dans les 18 contrôles. **Évolution, pas MVP** (tâche 5.9). Que Clerk émette un jeton d'identité utilisable ainsi est **à vérifier dans sa documentation** (tâche 5.10) : rien n'est affirmé ici sur ce que Clerk émet.

| Contrôle | Ce qui est propre à Google | À paramétrer |
|---|---|---|
| 4 (algorithme) | RS256 seul | liste d'algorithmes asymétriques autorisés, jamais `none` ni HMAC |
| 6 (émetteur) | `accounts.google.com` sans https accepté si l'émetteur est Google | rien : cette exception reste propre à Google |
| 7 (destinataire) | jeton d'agent de destinataire `PUBLIC_URL` (forme de `gcloud --audiences`) | destinataire attendu des jetons de programmes |
| 10 (durée de vie) | 3600 s au plus, durée des jetons de Google | durée maximale |
| 12, 13 (email) | email présent, `email_verified` en booléen ou en chaîne `"true"` | champ qui porte l'identifiant (email ou autre), et sa preuve de vérification |
| 14 (agent) | `hd` absent = compte de programme ; email en `.gserviceaccount.com` ; jeton obtenu par `gcloud` ou le serveur de métadonnées | comment le fournisseur distingue un programme d'une personne, et quel suffixe ou champ le prouve |
| 15 (organisation) | `hd`, domaine Google Workspace signé par Google | champ qui porte l'organisation, s'il existe ; à défaut, le domaine de l'email seul, garantie plus faible |
| 16, 17 (identifiant) | identifiant = partie de l'email avant `@`, domaine `ORG_DOMAIN` | règle de passage du champ choisi à l'identifiant |
| configuration | défaut `OIDC_ISSUER=https://accounts.google.com` ; client OAuth web Google | aucun défaut, émetteur obligatoire |

Les contrôles 1, 2, 3, 5, 8, 9 et 11 relèvent du standard et ne changent pas ; le contrôle 18 est fait par le cœur.

### Flux d'une requête

```text
 Poste ou bac à sable                Conteneur git-acl (une image, sans état)                  GitHub
 ───────────────────                 ───────────────────────────────────────────────           ──────────────
 git clone/fetch/pull ──HTTPS──▶  PORT  ┌───────────────────────────────────────────┐
 git push            ──(jeton en      │ Passerelle git-acl (seul port exposé)        │
                       mot de passe)  │  1. brique d'identité : qui est-ce ? ────────┼──▶ Google (fournisseur oidc)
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

**Lecture** : la passerelle authentifie, lit la tête H de `main`, calcule le filtre pour H (section 7), vérifie que l'historique est linéaire depuis la plus ancienne borne du filtre (début de période ou déplacement retenu), puis relaie l'opération vers l'adresse épinglée sur H, `http://127.0.0.1:<port>/<dépôt>.git@<H><filtre>.git`, avec le jeton de service. Cette adresse sert la vue de H même si `main` a avancé, et n'annonce que `HEAD` et `refs/heads/_<H>` (scénario 18) : la lecture est donc limitée de fait à un seul commit de `main`. La passerelle construit elle-même la liste des références annoncées au client (`HEAD` et `refs/heads/main` seulement, avec l'identifiant de la vue de H) au lieu de relayer celle de josh, et refuse toute demande d'une autre référence. L'adresse ordinaire, elle, servirait toutes les branches et étiquettes du dépôt amont, et une branche non fusionnée échappe à la coupure dans le temps (scénario 16). Le client ne choisit jamais le filtre (scénario 10).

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
| D6 | `@all` intégré = toute personne humaine du domaine — **validé, tranché par Antoine le 9/12/2026** (ancienne question T4) | garder `.org/groups/all.yaml` | une liste à tenir à jour en double de Google Workspace ; un nouvel arrivant oublié ne voit rien. Conséquence acceptée : un nouvel arrivant voit tout l'historique des dossiers ouverts à `@all` ; pour un historique coupé, utiliser un groupe explicite |
| D7 | Agents déclarés dans `.org/agents.yaml`, identifiant préfixé `agent-`, jamais couverts par `@all` ni membres d'un groupe | variable d'environnement (banc `tests/idp/`) ; agents dans `@all` ou dans des groupes | les droits restent dans le dépôt, auditables ; le préfixe empêche un humain de prendre l'identité d'un agent ; un agent reçoit ses droits explicitement, par son identifiant. **Limite** : qui peut obtenir un jeton pour le compte de service devient cet agent ; ce contrôle se fait dans Google Cloud, pas dans git-acl (prérequis de déploiement, section 10) |
| D8 | `.org/` lisible par toute personne humaine, par aucun agent, modifiable par les seuls super-admins ; clé `owners` des groupes refusée | `.org/` régi par le `.permissions` racine ; propriétaires de groupe | une règle fixe évite qu'un `.permissions` racine expose ou cache `.org/` par accident ; sans propriétaires, une seule règle d'écriture sur `.org/` |
| D9 | Un seul push = un ensemble de commits contrôlés sur le commit de base, tout ou rien | contrôle commit par commit avec écriture partielle | pas de demi-état dans le dépôt amont ; on ne s'accorde pas un droit pour l'utiliser dans le même push |
| D10 | Commits de fusion refusés au push ; lecture refusée (503) si `main` en contient après une coupure | accepter les fusions | une branche fusionnée après un octroi montre son contenu antérieur (scénario 06) |
| D11 | Commits dont les chemins n'ont pas les mêmes lecteurs refusés, sans option de contournement ; seule exception, un commit fait uniquement de renommages exacts (D29) | option de contournement de `docs/permissions-spec.md` | le message d'un commit mixte est visible en entier de tous les lecteurs de chaque chemin (scénario 03) ; l'option n'a jamais été définie |
| D12 | Un état des droits invalide au milieu de l'historique est transparent : on y lit un chemin si on le lit dans les états valides précédent et suivant ; sans état valide précédent, aucun droit. **Tranché par Antoine le 9/12/2026** (ancienne question T3) : avec D30, ce cas ne peut plus naître ni par la passerelle (le contrôle du push refuse tout fichier de droits invalide) ni directement sur GitHub ; cette règle reste comme défense de second rang si un administrateur lève la règle de branche | « invalide = aucun droit » | une faute faite pendant une levée de la règle puis corrigée ne coupe l'accès de personne ; l'historique de `brain/` antérieur à la migration reste invisible |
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
| D28 | **Ancien chemin d'un fichier déplacé masqué — tranché par Antoine le 9/12/2026** (limite 2 du bilan refusée : « il doit être supprimé »). Si le commit C déplace P vers Q par un renommage exact, que Q n'est pas visible à C pour une identité et que P lui serait visible, par la seule règle des droits, dans au moins une période antérieure à C, alors P n'est visible dans aucun commit antérieur à C de sa vue ; en chaîne, fichier par fichier (section 7). Un déplacement qui ne masque rien (P jamais lisible avant C) n'est pas retenu : ni borne ni chemin exclu | laisser les anciennes versions visibles à l'ancien chemin ; retenir tout déplacement vers un chemin invisible | un contenu confidentiel déplacé vers un dossier fermé restait lisible de tous ses anciens lecteurs ; josh sait le masquer (scénario 21). Retenir aussi les déplacements qui ne masquent rien mettrait une borne avant la migration d'un dépôt déjà utilisé (refus 503 pour tous si une fusion suit) et allongerait le filtre à chaque réorganisation d'un dossier fermé. Prix : masquage par excès d'un homonyme antérieur, historique réécrit chez les anciens lecteurs (même nature que la restriction d'un dossier), filtre plus long pour qui lisait le fichier déplacé, disparition qui révèle que le fichier existe encore (section 7, « Limites connues ») |
| D29 | Un commit fait **uniquement** de renommages exacts passe le contrôle des mêmes lecteurs si ses destinations ont les mêmes lecteurs entre elles et si les lecteurs de chaque destination sont inclus dans ceux de sa source (capacité `controle-push`) | refuser tout déplacement à travers une frontière de lecteurs (règle D11 seule) | sans cela, le seul moyen de déplacer serait une suppression puis un ajout, que D28 ne détecte pas ; avec D28, ce commit est pour chaque identité soit entier, soit absent (vérifié : C absent de la vue de qui ne lit pas la destination). Exiger des destinations aux mêmes lecteurs évite qu'une personne qui lit une seule destination voie le message qui parle de l'autre |
| D30 | **Écriture sur `main` réservée à la passerelle — tranché par Antoine le 9/12/2026** (limite 1 du bilan et question T3 : aucun commit sans passer par la passerelle). Règle de branche GitHub active sur `main`, dont la seule exemption est l'identité avec laquelle la passerelle écrit dans l'amont (section 10, prérequis n° 1 ; capacité `image-deployable`) | accès direct gardé pour les super-admins et les intégrations | GitHub.com n'exécute pas de contrôle personnalisé à la réception d'un push ; seule une règle de branche ferme la porte. Garantie « sauf action volontaire d'un administrateur du dépôt », constatable après coup mais pas empêchable ; les règles D12 et « Historique linéaire exigé pour la coupure » restent comme défense de second rang |
| D31 | **Identité en brique interchangeable — acté par l'échange du 9/12/2026**. Une seule question, « qui a fait cette requête ? » ; entrée : le jeton reçu de `git` ; sortie : une identité ou un refus (HTTP 401). Le cœur ne dépend que de l'identité rendue et ne lit jamais le jeton (capacité `identite`, section 3) | vérification Google câblée dans la passerelle | la version open source doit laisser le choix du fournisseur d'identité (Google pour commencer, Clerk ou d'autres, ou une vérification écrite par celui qui déploie). Forme technique non tranchée : question T10 |
| D32 | **Fournisseur `dev`, le jeton est l'identifiant — principe acté par l'échange du 9/12/2026 ; nom `dev`, variable `IDENTITY_PROVIDER` et garde-fous proposés, à confirmer**. **Amende la règle « aucun mode test dans le produit »** (posée par `tests/idp/README.md` et le vérificateur de référence) : amendée le 9/12/2026, à la suite de cet échange. Ce qui reste vrai : le fournisseur `oidc` n'a aucun mode test, seule la configuration change entre Google et le faux fournisseur. Ce qui change : le produit a un second fournisseur, `dev`, jamais choisi par défaut ni par repli, signalé au démarrage et dans chaque ligne de journal (capacité `identite`) | option `--as alice` sur la CLI ; garder « aucun mode test » et construire d'abord avec Google | construire la CLI en premier sans dépendre de Google ni d'un faux fournisseur ; avec `dev`, le cœur est exercé par la même interface qu'avec `oidc`. Risque : un interrupteur qui permet de se faire passer pour n'importe qui ; parades : garde-fous et question T11 |
| D33 | **Frontière : la brique dit seulement « qui est-ce »** ; tout ce qui vient du dépôt (`.org/agents.yaml`, groupes, `@all`, super-admins) reste dans le cœur — choix de cette proposition | brique qui lit aussi la table des agents | la table se lit à la tête de chaque requête (D25) ; une brique sans accès au dépôt peut devenir un service externe (T10, option 2) sans changer d'interface ; une seule table d'agents pour tous les fournisseurs |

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
| 5 | Format des identités ? | **B** : identifiant = partie de l'email avant `@`, domaine unique `ORG_DOMAIN`, minuscules ; agents par `.org/agents.yaml` | conforme à l'étude d'identité ; un externe ou un second domaine exigera un format `version: 3` (option A gardée en question ouverte). **Élément versé au dossier le 9/12/2026** (échange d'architecture, sans trancher) : un outil open source qui ne gère que la connexion unique d'entreprise (SSO, *single sign-on* : une seule connexion, celle de l'entreprise, ouvre tous les outils) prend comme identifiant de membre l'identifiant que lui donne cette connexion unique. Avec une brique d'identité interchangeable (D31), la forme de l'identifiant rendu dépendra du fournisseur |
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

Un chemin est visible dans un commit pour une identité si et seulement si elle a le droit de le lire dans l'état des droits de ce commit **et** dans tous les états des droits suivants jusqu'à la tête, **et** s'il n'est pas l'ancien chemin d'un fichier déplacé plus tard vers un chemin invisible (capacité `vue-filtree`, exigences « Règle de visibilité » et « Fichier déplacé vers un chemin invisible »). `.org/` est à part : visible pour un humain à partir du premier état des droits valide de l'historique (pas avant), jamais pour un agent.

**Fichier déplacé (D28, tranché par Antoine le 9/12/2026)**. Un *déplacement* est, dans un commit de `main`, un fichier dont le chemin change sans que son contenu change (renommage exact). **Un déplacement de P vers Q au commit C n'est retenu pour une identité que si (i) Q n'est pas visible au commit C dans sa vue, et (ii) P serait visible pour elle, par la seule règle des droits, dans au moins une période antérieure à C.** Pour un déplacement retenu, P n'est visible dans aucun commit antérieur à C dans cette vue. Un déplacement non retenu n'ajoute ni borne ni chemin exclu : exclure un chemin déjà invisible ne change rien à la vue (vérifié : même identifiant de tête avec ou sans, scénario 21). Cette condition ne change donc aucune vue : elle évite seulement des bornes et des exclusions inutiles, ce qui compte pour la longueur du filtre et pour l'exigence sur les fusions, qui part de la plus ancienne borne. La règle s'applique en chaîne (P→Q puis Q→R : si R est invisible au commit du second déplacement et que Q était lisible avant lui, Q est masqué avant lui, donc invisible au commit du premier, donc P, s'il était lisible avant le premier, est masqué avant le premier) et fichier par fichier. Conséquences :
- **masquage par excès, assumé** : un fichier sans rapport qui a existé plus tôt au même chemin P est masqué lui aussi avant C ;
- un fichier recréé à P après C est visible normalement ;
- un dossier déplacé est traité fichier par fichier : un fichier supprimé du dossier avant le déplacement n'a pas été déplacé, son passé reste visible comme pour tout fichier supprimé ;
- si le dossier d'arrivée était ouvert au moment du déplacement puis est fermé plus tard, la règle de visibilité rend Q invisible à C, donc P est masqué avant C : fermer un dossier masque aussi la vie antérieure des fichiers qui y ont été déplacés ;
- le commit C lui-même, et les commits qui ne touchaient que le fichier déplacé, disparaissent de la vue de ceux qui ne lisent pas la destination ; un commit qui touchait aussi d'autres fichiers visibles reste, avec son message d'origine (limite « Message d'un commit devenu mixte » ci-dessous) ;
- **prix pour les copies existantes** : une personne qui avait déjà cloné reçoit une mise à jour forcée, son historique est réécrit à partir du premier commit qui touchait l'ancien chemin, et les anciennes versions restent sur son disque tant qu'elle ne nettoie pas (`git reset --hard origin/main`, `git reflog expire --expire=now --all`, `git gc --prune=now`). Même nature que la restriction d'un dossier (limites connues ci-dessous) ;
- une réorganisation à l'intérieur d'un dossier qu'une identité ne lit pas (P et Q tous deux dans ce dossier) n'est pas retenue pour elle : son filtre et sa vue sont inchangés ;
- dans un dépôt déjà utilisé, un renommage antérieur au commit de migration M n'est retenu pour personne (aucun droit avant M) : il n'ajoute pas de borne, et une fusion antérieure à M ne déclenche pas le refus 503 de l'exigence sur les fusions.

**Ce qui n'est pas un déplacement** (non détecté, constaté sur le banc, scénario 21) : un renommage avec modification dans le même commit ; une suppression puis un ajout du même contenu dans deux commits ; une copie puis la suppression de l'original. Ce sont une suppression et une création : l'historique d'un fichier supprimé reste visible, comme partout ailleurs. Le geste documenté pour retirer un fichier de la vue de ceux qui ne lisent pas la destination est donc : le déplacer par un renommage seul (`git mv`, sans le modifier dans le même commit), puis le modifier dans un commit suivant. Le contrôle du push accepte ce renommage seul (D29) et refuse le renommage avec modification à travers une frontière de lecteurs, avec un message qui donne ce geste. Limite résiduelle à faire accepter (section « Limites connues »).

**Détection des déplacements**, déterministe, à partir du dépôt seul (la passerelle n'a pas d'état) :

```sh
git log --first-parent --diff-filter=R --find-renames=100% --name-status --format='commit %H' main
```

Une ligne `R100<tabulation>ancien<tabulation>nouveau` par fichier déplacé, sous la ligne `commit <identifiant>` du commit qui le déplace ; un dossier déplacé donne une ligne par fichier. Mesure : de l'ordre du centième de seconde (0,006 à 0,012 s mesurés) sur un dépôt de 47 Mio (environ 50 Mo) et 252 commits (scénario 21 ; ordre de grandeur, machine locale). Des fichiers de même contenu déplacés ensemble sont appariés par nom identique d'abord, puis dans l'ordre des noms. La détection est insensible à la limite de détection des renommages de git (réglage `diff.renameLimit`, qui ne vise pas les renommages exacts) : 1 402 renommages trouvés quelle que soit la valeur de la limite (relecture du 9/12/2026), même sortie avec la valeur 1 sur le banc (scénario 21). **La détection et l'appariement dépendent de l'implémentation de git** : la version de git de l'image est épinglée (capacité `image-deployable`, « Contenu de l'image »), et une montée de version de git est une opération à tester, car elle peut changer les déplacements trouvés, donc des identifiants de vue (tâche 2.11). Le filtre ne suit que les ancêtres de chaque borne : seul l'historique linéaire compte après la plus ancienne borne, ce qui est le cas puisque la passerelle refuse les fusions sur `main` (D10), que la règle de branche les refuse aussi (D30), et qu'aucune borne ne tombe avant le commit de migration (aucun droit avant lui, donc aucun début de période ni déplacement retenu) : les fusions d'un dépôt déjà utilisé, antérieures à la migration, ne comptent pas.

### Algorithme

1. **États des droits** : on suit `main` par le premier parent, de la racine à la tête H. Seuls les commits qui modifient `.org/` ou un `.permissions` changent l'état. Un état invalide est remplacé par la règle D12.
2. **Dossiers à droits propres** : Z = tous les dossiers qui portent un `.permissions` dans **au moins un** état de l'historique, plus la racine.
3. **Cellules** : chaque chemin appartient au plus profond dossier de Z qui le contient ; une cellule est donc un dossier de Z moins ses sous-dossiers de Z. Dans un état donné, le rôle est le même pour tous les chemins d'une cellule (ils ont les mêmes dossiers à `.permissions` au-dessus d'eux), ce qui permet de ne calculer que par cellule.
4. **Début de période** de chaque cellule : le plus ancien commit de droits G tel que la cellule est lisible dans tous les états de G à H. Pas lisible à H : jamais visible. Lisible depuis le premier commit : pas de coupure.
5. **Déplacements retenus** : on lit les déplacements par la commande ci-dessus et on les parcourt du plus récent au plus ancien. Un déplacement de P vers Q au commit C est retenu pour l'identité si (i) Q n'est pas visible à C (sa cellule n'est pas lisible à C ou commence après C, ou Q est lui-même l'ancien chemin d'un déplacement retenu plus récent) **et** (ii) la cellule de P est lisible, par la seule règle des droits, dans au moins un état des droits antérieur à C (on ignore ici les coupures et les masquages : il suffit que P ait été lisible un moment). P est alors caché dans tous les commits antérieurs à C. Un déplacement non retenu est ignoré : ni borne ni exclusion.
6. **Bornes** : l'ensemble trié B1 < B2 < … < Bk des débuts de période distincts et des commits de déplacements retenus, **dans l'ordre de l'historique**, du plus ancien au plus récent. Pour les commits antérieurs à Bj (et postérieurs ou égaux à Bj-1), sont cachés : les cellules dont le début est ≥ Bj, et les anciens chemins des déplacements retenus dont le commit est ≥ Bj. Chaque période cumule donc toutes les restrictions en vigueur pendant cette période (droits et chemins déplacés). Dans une période, l'exclusion d'un ancien chemin P n'est écrite que si P est dans ce que l'identité lit pendant cette période (une cellule visible) : sinon elle ne changerait rien. La « plus ancienne borne » de l'exigence sur les fusions (capacité `vue-filtree`) est B1.
7. **Forme** : `:~(history="no-splice")[:rev(<B1:F0,<B2:F1,…,_:Fk)]`. Se lit : « pour les commits antérieurs à B1, garder F0 ; antérieurs à B2, garder F1 ; … ; pour les autres (`_`), garder Fk » ; la première règle qui correspond l'emporte ; `history="no-splice"` empêche josh de recoller l'historique antérieur. Un seul `:rev`, au premier niveau. Les Bj sont des identifiants de commit complets (40 caractères). F0 vaut `empty` si rien n'est visible avant B1. Sans aucune borne : Fk seul. **La passerelle MUST trier les bornes dans l'ordre de l'historique** : inversées, elles laissent fuir (scénario 21).
8. **Expression d'une période** (formes du tableau ci-dessous) : si la cellule racine est visible, `:exclude[…]` des sous-arbres cachés et des anciens chemins masqués ; sinon, composition `:[…]` des sous-arbres visibles, dont on exclut les anciens chemins masqués. Un sous-arbre caché qui contient une cellule visible s'écrit `:[::d]:exclude[::d/visible/]` (ré-inclusion à l'intérieur de l'exclusion), et ainsi de suite en descendant. Un chemin caché, ancien chemin d'un fichier déplacé compris, s'écrit **sans barre finale**, un chemin visible **avec** (D23). `.org/` est ajouté pour un humain à partir du premier état valide (il compte comme une cellule dont le début de période est ce commit), exclu pour un agent. Les anciens chemins s'écrivent un par fichier, à partir de la sortie de la commande de détection, sans compactage par dossier au MVP : un fichier supprimé d'un dossier avant que ce dossier soit déplacé n'apparaît pas dans cette sortie et reste visible avec son historique (vérifié, scénario 21). L'exclusion du dossier entier (`::dev/projet-x`) masquerait aussi ce fichier : elle n'est pas utilisée.

Exemple, carole devenue directrice RH au commit G, tout le reste étant visible depuis le premier commit :
`:~(history="no-splice")[:rev(<G:exclude[::rh/direction],_:nop)]` (`nop` : filtre qui ne change rien).

Exemples vérifiés (scénario 21) pour bob, qui lit tout sauf `rh/direction/`, quand `dev/secret.md` est déplacé vers `rh/direction/` au commit C :
- déplacement seul : `:~(history="no-splice")[:rev(<C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])]` ;
- autre droit (`rh/private/`) accordé au commit G **après** C : `:rev(<C:exclude[::rh/direction,::rh/private,::dev/secret.md],<G:exclude[::rh/direction,::rh/private],_:exclude[::rh/direction])` ;
- G **avant** C : `:rev(<G:exclude[::rh/direction,::rh/private,::dev/secret.md],<C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])` ;
- deux fichiers déplacés à deux commits Ca puis Cb : `:rev(<Ca:exclude[::rh/direction,::dev/a.md,::dev/b.md],<Cb:exclude[::rh/direction,::dev/b.md],_:exclude[::rh/direction])` ;
- dossier `dev/projet-x/` déplacé au commit Cx, écrit fichier par fichier depuis la commande de détection : `<Cx:exclude[::rh/direction,::dev/projet-x/x1.md,::dev/projet-x/sous/x2.md]` dans la chaîne, `dev/projet-x/ancien.md`, supprimé avant Cx, restant visible ;
- vue d'un agent qui lit `company-brain/` et `dev/`, quand `dev/a.md` est déplacé vers `rh/direction/` au commit C : `:rev(<C:[::company-brain/,::dev/]:exclude[::dev/a.md],_:[::company-brain/,::dev/])` ;
- réorganisation à l'intérieur de `rh/direction/` (`rh/direction/a.md` renommé dans ce même dossier) : non retenue pour bob ; la retenir à tort (borne de plus, exclusion de `rh/direction/a.md`) donne le même identifiant de tête.

(ces formes s'écrivent, comme toujours, à l'intérieur de `:~(history="no-splice")[…]`).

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
| `:~(history="no-splice")[:rev(<C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])]` | fichier déplacé au commit C vers un dossier fermé, pour qui lit tout sauf `rh/direction` : anciennes versions et commits qui ne touchaient que lui masqués, fichier recréé plus tard au même chemin visible, push accepté ; combinaisons avec un autre octroi et plusieurs déplacements (section 7, « Algorithme ») : bornes de la plus ancienne à la plus récente, chaque période cumule ses restrictions ; dossier déplacé écrit fichier par fichier | 21 |
| `:rev(<C:[::company-brain/,::dev/]:exclude[::dev/a.md],_:[::company-brain/,::dev/])` | vue composée de plusieurs dossiers (agent) avec un ancien chemin masqué | 21 |
| `<dépôt>.git@refs/heads/main<filtre>.git` | lecture limitée à `HEAD` et `refs/heads/main` (un objet d'une autre branche est refusé) ; **ne limite pas l'écriture** : un push vers une autre branche est accepté | 16 |
| `<dépôt>.git@<commit amont de 40 caractères><filtre>.git` | vue d'un commit amont précis, même si `main` a avancé, aussi avec `:rev` (mêmes identifiants que la vue non épinglée) ; annonce `HEAD` et `refs/heads/_<commit>` ; un push vers `refs/heads/main` par cette adresse est accepté si `main` est encore ce commit, refusé sinon ; un push vers `refs/heads/_<commit>` est refusé. Identifiant abrégé : HTTP 400 ; inconnu : HTTP 500 ; ne se combine pas avec `@refs/heads/main` | 18, 20 |

**Un chemin caché s'écrit sans barre finale, un chemin visible avec** (`:exclude[::rh/direction]`, `:[::rh/]:exclude[::rh/direction]`, `:exclude[:[::rh]:exclude[::rh/public/]]`). Avec ou sans barre finale, la vue et ses identifiants de commit sont les mêmes (scénario 20). Mais josh accepte un **fichier** poussé au nom d'un dossier et remplace par ce fichier le dossier entier dans le dépôt amont, contenu caché compris, dans deux cas : le dossier est retiré par une exclusion écrite avec barre finale (`:exclude[::rh/direction/]`, scénario 17 ; `:exclude[:[::rh/]:exclude[::rh/public/]]`, forme du scénario 15, scénario 20), ou il est inclus sans barre finale autour d'une exclusion (`:[::rh]:exclude[::rh/direction]`, scénario 20). Avec la règle ci-dessus, le même push est sans effet sur le contenu caché (scénarios 17, 20). La passerelle refuse de toute façon un tel fichier avant josh (capacité `controle-push`, exigence « Chemins proches d'un chemin du dépôt refusés »).

**Adresse servie par la passerelle** : toujours l'adresse épinglée sur la tête H du calcul (D20), en lecture comme en écriture. Elle n'annonce qu'une référence, ce qui limite déjà la lecture à un commit de `main` ; la forme `@refs/heads/main` n'est donc pas utilisée (les deux ne se combinent pas : `@<commit>@refs/heads/main` et `@refs/heads/main@<commit>` sont refusés, scénario 20). Avec un filtre coupé dans le temps (`:rev`), elle donne les mêmes identifiants que la vue non épinglée, un clone existant avance en rapide vers une vue épinglée plus récente, et la garde au push tient (scénario 20). Le nom annoncé `refs/heads/_<H>` n'accepte aucun push : l'écriture vise `refs/heads/main`.

**Formes interdites** : `:pin` ; `:rev` placé dans une composition (refusé par josh, scénario 06) ; `:rev` sans `history="no-splice"` (l'historique antérieur fuit, scénario 13) ; `<=G` (refusé par josh) ; deux-points doublés devant une composition, `::[]` (refusé, scénario 13 ; `empty`, `:empty`, `[]` et `exclude[:/]` sont équivalents, la forme retenue est `empty`) ; une exclusion suivie d'une inclusion en chaîne, qui ne rouvre rien (scénario 15) ; écrire toutes les périodes d'accès dans `:rev` (les anciennes restent visibles, scénario 13) ; un chemin caché écrit avec barre finale, ou une inclusion sans barre finale autour d'une exclusion (scénarios 17, 20) ; l'adresse sans épinglage, qui sert toutes les branches (scénario 16) ; **des bornes de `:rev` qui ne sont pas dans l'ordre de l'historique** (de la plus ancienne à la plus récente) : inversées, le masquage d'un fichier déplacé ne s'applique plus, ou un dossier antérieur à son octroi redevient visible (scénario 21).

**À prouver** : ré-inclusion sur plus de deux niveaux ; longueur maximale de filtre acceptée par josh-proxy, qui croît avec le nombre de fichiers sortis d'un dossier que l'identité lit vers un chemin qu'elle ne lit pas (tâche 6.8) ; et l'algorithme complet sur les cas du tableau suivant (tâches 2.5 et 2.10).

### Cas de la règle de visibilité

| Cas | Effet pour claire (lit `rh/`, jamais `rh/direction/`) |
|---|---|
| `rh/direction/` supprimé au commit S | rien de `rh/direction/`, dans aucun commit |
| `rh/direction/.permissions` supprimé au commit S | `rh/direction/` visible à partir de S, état à S |
| `rh/direction/` renommé `rh/comite/` avec son `.permissions` | ni l'un ni l'autre, dans aucun commit |
| `inherit: false` → `true` au commit O | `rh/direction/` visible à partir de O, état à O |
| carole : octroi G1, retrait R, octroi G2 | pour carole : visible à partir de G2 seulement ; un clone fait entre G1 et R ne peut plus avancer en rapide |
| `rh/notes.md` déplacé par `git mv` vers `rh/direction/notes.md` au commit C | aucune version de `rh/notes.md` antérieure à C ; ni C ni les commits qui ne touchaient que ce fichier |
| même déplacement, avec modification dans le même commit | refusé au push (D11 ; l'exception D29 ne vaut que pour un renommage seul) ; s'il était fait hors passerelle : non détecté, versions antérieures de `rh/notes.md` visibles |
| `rh/notes.md` supprimé au commit M, même contenu ajouté sous `rh/direction/` ensuite | non détecté : versions antérieures à M visibles |
| `rh/notes.md` déplacé vers `rh/comite/notes.md` (lu par claire) au commit C, puis `rh/comite/` fermé au commit F | ni `rh/comite/notes.md` ni `rh/notes.md`, dans aucun commit |
| `rh/direction/a.md` renommé `rh/direction/archives/a.md` | rien ne change : déplacement non retenu pour claire, filtre et vue inchangés |
| dépôt déjà utilisé : renommage puis fusion avant le commit de migration M | déplacement non retenu (aucun droit avant M) ; vue servie, qui commence à M |

### Limites connues

- **Message d'un commit devenu mixte — à confirmer par Antoine** (limite 1 de `proposal.md`). Un commit accepté normalement, parce que ses chemins avaient alors les mêmes lecteurs, devient mixte après une restriction ou un déplacement ultérieur : il reste visible, réduit à ses changements visibles, avec son message d'origine, chez ceux qui lisent encore l'un de ses chemins (constaté au scénario 21 : le commit « secret v3 et autre » reste visible avec son message chez bob après le déplacement de `dev/secret.md`). Le cas existe donc en fonctionnement normal, pour tout commit antérieur à un changement de lecteurs. Le contrôle du push (D11) ne vaut que pour les lecteurs au moment du push. Antoine n'avait refusé que la forme « commit mixte fait directement sur GitHub », que la règle de branche (D30) réserve à une levée volontaire par un administrateur du dépôt (scénario 03).
- **Commits faits directement sur GitHub — cas résiduel** : ils échappent à tous les contrôles du push, mais ne sont possibles que si un administrateur du dépôt lève volontairement la règle de branche (procédure de secours, section 10). Une telle levée est constatable après coup dans GitHub, pas empêchable.
- **Déplacement non détecté — à confirmer par Antoine** : seul un renommage exact masque les anciennes versions (D28). Un renommage avec modification dans le même commit (refusé au push à travers une frontière de lecteurs), une suppression puis un ajout en deux commits, ou une copie puis la suppression de l'original sont une suppression et une création : l'ancien chemin garde son historique visible. Geste documenté : `git mv` seul, puis modification dans un commit suivant. Placer un contenu confidentiel dans un dossier fermé dès sa création reste le plus sûr.
- **La disparition d'un fichier déplacé révèle qu'il existe encore — à confirmer par Antoine** (limite 8 de `proposal.md`). Après un déplacement vers un dossier fermé, la personne qui lisait le fichier voit son historique réécrit et le fichier disparaître de tout son passé, alors qu'une simple suppression laisserait un commit de suppression visible. Elle peut en déduire que le fichier existe toujours, à un endroit qu'elle ne lit pas ; elle n'apprend ni son contenu actuel ni où il se trouve. C'est la conséquence directe du masquage demandé (D28).
- **Longueur du filtre avec des fichiers déplacés** : chaque fichier sorti d'un dossier qu'une identité lit, vers un chemin qu'elle ne lit pas, ajoute son ancien chemin à son filtre, pour tout l'historique (un dossier de mille fichiers qu'elle lisait ajoute mille chemins). Une réorganisation à l'intérieur d'un dossier fermé, ou un déplacement d'un chemin qu'elle n'a jamais lu, n'ajoute rien (déplacement non retenu). La longueur maximale d'adresse acceptée par josh-proxy n'est pas mesurée (tâche 6.8) ; au-delà, vue indisponible (HTTP 503) pour l'identité concernée. Pas de compactage par dossier au MVP.
- **Nom caché devinable par qui écrit dans le dossier** : claire, `write` sur `rh/`, voit son push de `rh/direction/x.md` refusé et celui de `rh/zzz/x.md` accepté ; elle sait donc que `rh/direction` existe. Elle peut même tester sans rien écrire, en ajoutant au push un chemin refusé à coup sûr. C'est inhérent au contrôle des écritures ; le message, lui, ne dit ni le rôle ni si le chemin existe.
- **Clone qui échoue sur un dépôt très actif** : si `main` change entre deux requêtes d'un même clone, le clone est refusé et doit être relancé (section 3).
- **Taille du filtre** : aucun plafond fixe de dossiers à droits propres ni de périodes (D26). Le plafond technique de josh-proxy reste à mesurer (tâche 6.7) et sera consigné ici ; au-delà, la vue de l'identité concernée est indisponible (HTTP 503), jamais élargie.
- **Fichier de plus de 100 Mio** : impossible à stocker, comme sur GitHub sans Git LFS (D26).
- **Nombre d'agents** : la table des agents tient dans un seul fichier de 64 Kio au plus (D27), donc de l'ordre de 800 à 1 000 agents au plus ; au-delà, il faudra une évolution du format (hors MVP).
- **Restreindre un dossier ouvert réécrit l'historique chez ses anciens lecteurs — acceptation attendue d'Antoine** (limite 3 de `proposal.md`). Chaque copie existante reçoit une mise à jour forcée. Le coût réel est le **volume** : chaque copie retélécharge sa nouvelle vue presque en entier, autant qu'un clone neuf, parce que les commits réécrits n'ont plus d'ancêtre commun avec l'ancienne copie. Le scénario 08 (356 octets) portait sur un dépôt minuscule et une période d'accès récente ; il ne vaut pas pour un dossier présent depuis le début. Mesures du scénario 22 (dépôt de 47 Mio, soit environ 50 Mo, et 250 commits ; copie existante de la vue complète ; 1 Mio = 1 048 576 octets, 1 Mo = 1 000 000 octets). Les temps ne sont qu'un ordre de grandeur, pas des valeurs reproductibles : moins d'une seconde en local pour chaque récupération et chaque clone, réseau non compris.

  | Dossier caché | Reçu par la copie | Clone neuf de la nouvelle vue | Identifiants de commit changés | Disque de la copie (avant, après nettoyage) |
  |---|---|---|---|---|
  | ≈ 10 % du contenu | 450 objets, 43 Mio (environ 45 Mo) | 43 Mio (environ 45 Mo) | 225 sur 225 | 91 Mio (environ 95 Mo), puis 43 Mio |
  | ≈ 90 % du contenu | 98 objets, 4,6 Mio (environ 4,8 Mo) | 4,8 Mio (environ 5 Mo) | 49 sur 50 | 52 Mio (environ 55 Mo), puis 4,8 Mio |

  Réalignement d'une copie (capacité `vue-filtree`, exigence « Réalignement d'une copie après une réécriture ») : sans commit local, `git fetch` puis `git reset --hard origin/main` ; avec un commit local sur un fichier resté visible, `git pull --rebase` fonctionne, comme `git pull` sans option quand le réglage `pull.rebase true` est posé (recommandé par `docs/protocol.md`) ; sans ce réglage, `git pull` sans option est refusé, et `git pull --no-rebase` l'est toujours ; avec un commit local qui touche le dossier désormais caché, `git pull --rebase` s'arrête sur un conflit, et la suite qui marche est `git rebase --abort`, `git format-patch --binary -1 -o <dossier>`, `git reset --hard origin/main`, `git apply --index --exclude='<dossier caché>/*' <fichier>`, commit, push. Nettoyage du disque : `git reflog expire --expire=now --all && git gc --prune=now`. Un fichier déplacé vers un dossier fermé (D28) a le même prix.
- **Groupe inconnu, et appartenance à un groupe** : le refus `groupe inconnu « x »` permet à un admin de dossier de tester l'existence d'un groupe. De même, l'acceptation ou le refus d'un commit fait uniquement de déplacements (D29) dépend des membres des groupes cités dans les droits des deux chemins : en essayant des déplacements, quelqu'un qui administre un dossier peut tester si une personne appartient à un groupe qu'il ne peut pas lire dans `.org/` (section 8). Sans effet pour un humain, qui lit `.org/` ; un agent admin d'un dossier pourrait l'utiliser. La règle ne change pas.
- **Clone partiel et clone superficiel** (scénario 12) : `git clone --filter=blob:none` (ne télécharger les contenus qu'à la demande) n'est pas pris en charge, le serveur l'ignore et fait un clone complet de la vue ; `git clone --depth=1` (seulement le dernier commit) fonctionne.

## 8. Ensemble des lecteurs (contrôle des commits mixtes)

Définition normative : capacité `resolution-droits`, exigence « Ensemble des lecteurs d'un chemin ». Pour un chemin P, c'est le couple (A, S) : A est vrai si `@all` donne au moins `read` sur P par la chaîne d'héritage effective ; S est l'ensemble des identifiants qui ont au moins `read` sur P (membres des groupes, identifiants cités, super-admins), réduit aux seuls agents quand A est vrai. Deux chemins ont les mêmes lecteurs si leurs couples sont égaux. Pour `.org/`, A est vrai et S est vide.

**Inclusion** (pour D29, capacité `resolution-droits`, exigence « Lecteurs inclus dans ceux d'un autre chemin ») : les lecteurs de Q sont inclus dans ceux de P si A_Q vrai implique A_P vrai, et si chaque identifiant de S_Q est dans S_P ou, quand A_P est vrai, est une personne humaine. Autrement dit, quiconque lit Q lit P. Dans `brain/` migré, les lecteurs de `rh/direction/` sont inclus dans ceux de `rh/` : un commit qui ne fait que `git mv rh/x.md rh/direction/x.md` passe. Confidentialité : ce contrôle n'a lieu que si la personne peut écrire, donc lire, tous les chemins du push (D17) ; il ne révèle aucun nom caché. Il révèle en revanche, en plus de « mêmes lecteurs ou non », le sens de l'inclusion entre les lecteurs de chemins qu'elle lit, et donc, par essais, une partie de la composition de ces lecteurs : quelqu'un qui administre un dossier peut écrire des droits qui citent une personne et un groupe, puis tester un déplacement pour savoir si cette personne appartient à un groupe qu'il ne peut pas lire dans `.org/`. Ce n'est un écart que pour un agent, qui ne lit pas `.org/` ; même famille que la limite « Groupe inconnu » (section 7), règle inchangée.

Le contrôle du push le calcule dans l'état des droits produit par le commit contrôlé, puisque c'est cet état qui décide, avec les suivants, qui voit le commit (section 7). Dans `brain/` migré : `dev/`, `rh/` et `.org/` ont (vrai, {}) ; `company-brain/` a (vrai, {agent-brain}) ; `rh/direction/` a (faux, {antoine, carole, etienne}).

## 9. Les 7 contrôles de `docs/permissions-spec.md`

| N° | Contrôle existant | Au MVP | Détail |
|---|---|---|---|
| 1 | Rôle par chemin (avec diff sémantique de `.permissions`, règles `.org/`) | **modifié** | sans `files:`, plus de diff sémantique : tout changement de `D/.permissions` exige `admin` sur D ; `.org/` modifiable par les seuls super-admins |
| 2 | Anti-effacement de contenu caché (refus 403) | **remplacé** | josh-proxy préserve le contenu caché quand on supprime un dossier visible (scénario 05) ; écrire hors vue est refusé explicitement (`non-autorise`) |
| 3 | Refus du push direct si `push_mode: pr` | **reporté** (phase 2) | la clé `push_mode` est refusée dès la validation |
| 4 | Validation syntaxique et sémantique, auto-exclusion | **dans le MVP, modifié** | format plus strict ; seule l'auto-exclusion de `.org/admins.yaml` reste (décision n°4) |
| 5 | Frontière de confidentialité des messages (commits mixtes) | **dans le MVP, modifié** | par ensemble des lecteurs (section 8), sans « flag » de contournement, qui n'a jamais été défini ; seule exception, un commit fait uniquement de renommages exacts vers des lecteurs inclus (D29) |
| 6 | Filtre imposé par le serveur | **dans le MVP** | adresse unique, 404 pour toute syntaxe de filtre ; josh-proxy jamais exposé |
| 7 | Pas d'entrée `files:` orpheline | **sans objet** | `files:` refusé |

Contrôles ajoutés : branche `main` seule, avance rapide, historique linéaire, écriture sur la tête contrôlée (adresse épinglée), options de push refusées, refus unique `non-autorise` et un seul motif par chemin, chemins piégés (nom d'un chemin caché, casse, forme Unicode, liens symboliques, sous-modules), taille d'un fichier et d'un push aux seuils de GitHub (D26), taille d'un fichier de droits limitée à 64 Kio (D27), tout ou rien, refus explicite du dépôt amont, résultat relu dans le dépôt amont.

## 10. Prérequis de déploiement

Ces points ne dépendent pas du produit ; sans eux, ses garanties ne tiennent pas.

1. **Seule la passerelle met à jour `main` — obligatoire, tranché par Antoine le 9/12/2026 (D30)**. Sur le dépôt amont, une règle de branche (« ruleset » chez GitHub) réserve la mise à jour de `main` à la seule identité avec laquelle la passerelle écrit dans l'amont (capacité `image-deployable`, exigence « Écriture sur main réservée à la passerelle »). Sur GitHub.com : *Settings → Rules → Rulesets → New branch ruleset*, état *Active*, cible `main`, règles « Restrict updates » (bloquer les mises à jour), « Restrict deletions » (bloquer la suppression), « Block force pushes » (bloquer les écritures forcées) et « Require linear history » (historique linéaire), et une liste d'exemption (« Bypass list ») réduite à la seule identité de la passerelle. Aucune application tierce (intégration GitHub, robot, intégration continue) n'écrit directement.
2. **Lecture du dépôt GitHub réservée** aux super-admins et à l'identité de la passerelle : la règle du point 1 ne limite que l'écriture, pas la lecture. Quiconque lit le dépôt GitHub lit tout, contenu caché compris.
3. **Identité de la passerelle chez GitHub** limitée au seul dépôt amont, en lecture et écriture. Au MVP, c'est le jeton de la variable `UPSTREAM_TOKEN` ; la forme de cette identité est la question T8 (section 12).
4. **Client OAuth web Google** (application déclarée chez Google pour la connexion) avec l'adresse de retour `PUBLIC_URL/auth/callback`, pour le fournisseur `oidc`. Une instance déployée pour des utilisateurs réels utilise `oidc` : le fournisseur `dev` est réservé au développement local (D32).
5. **Comptes de service des agents** : dans un projet Google Cloud de l'entreprise, sans clé exportée, avec une liste nominative des personnes et services autorisés à les utiliser (quiconque peut obtenir un jeton pour le compte devient l'agent, D7) ; jeton demandé avec l'email inclus (capacité `identite`).
6. **Aucun cache partagé** (proxy d'entreprise, réseau de diffusion) entre les clients et la passerelle qui ignorerait `Cache-Control: no-store, private`.
7. **Mémoire et dossier temporaire de l'instance** dimensionnés pour recevoir un push de 2 Gio, limite de GitHub (D26) : la passerelle reçoit tout push dans un dépôt temporaire avant de le contrôler, et sur Cloud Run ce dossier consomme la mémoire de l'instance. Valeur à fixer après mesure (tâche 7.7).

### Ordre de mise en service

1. **Commit de migration** qui ajoute `.org/` et les `.permissions`, fait directement sur GitHub par un super-admin (pour `brain/` : tâche 10.1).
2. **Activation de la règle de branche** de `main` (prérequis n° 1).
3. **Démarrage de la passerelle**.

Après l'étape 2, toute écriture passe par la passerelle : plus de demande de fusion fusionnée sur GitHub, plus de robot ni d'intégration continue qui écrit directement (un robot qui doit écrire devient un agent déclaré dans `.org/agents.yaml` et pousse à travers la passerelle).

**Dépôt déjà utilisé** (réponse à la question d'Antoine du 9/12/2026 sur T6 : « il suffit de rajouter les permissions ? »). Oui : un dépôt existant se met en service par le seul commit de migration qui ajoute les fichiers de droits, puis les étapes 2 et 3. Conséquences : toutes les écritures passent ensuite par la passerelle ; une seule branche, `main`, à historique linéaire (les autres branches ne sont ni servies ni modifiables, D10) ; l'historique antérieur au commit de migration est invisible à travers la passerelle, pour tous, `.org/` compris (règle actuelle, D12) ; ses renommages et ses fusions ne gênent pas : aucun déplacement antérieur au commit de migration n'est retenu (section 7), la plus ancienne borne est donc au plus tôt ce commit, et une fusion antérieure ne déclenche pas le refus 503 de l'exigence sur les fusions (capacité `vue-filtree`). L'alternative qui garderait cet historique est la question T9 (section 12), non tranchée ; le choix du dépôt réel reste la question T6.

### Procédure de secours

Après la mise en service, une écriture directe sur GitHub est **exceptionnelle** : un administrateur du dépôt GitHub désactive volontairement la règle de branche, fait la correction directement sur GitHub, puis réactive la règle (capacité `image-deployable`, exigence « Procédure de secours sur le dépôt amont »). Cas prévus par la spécification : plus aucun super-admin réel après une faute de frappe dans `.org/admins.yaml` (capacité `format-permissions`) ; fichier de droits invalide à la tête, qui rend la passerelle indisponible pour tous, push compris. Pendant la levée, tout ce qui est écrit échappe aux contrôles du push ; les règles D12 (état invalide transparent), « Fichiers de droits invalides à la tête de main » (HTTP 503) et « Historique linéaire exigé pour la coupure » (HTTP 503) sont la défense de second rang.

### Ce que garantit la règle de branche (documentation de GitHub, relevé du 9/12/2026)

- **Pas de contrôle personnalisé côté GitHub.com** : GitHub.com n'exécute pas de script fourni par le client à la réception d'un push (« pre-receive hook ») ; c'est réservé à GitHub Enterprise Server, la version qu'on installe chez soi. Un contrôle sur le poste de la personne (« hook » local) se désactive : il ne garantit rien. C'est la passerelle qui joue ce rôle pour tout ce qui passe par elle ; la règle de branche ferme le reste. (page GitHub « About pre-receive hooks »)
- **Offre requise** : pour un dépôt privé, les règles de branche demandent l'offre Pro (dépôt d'un compte personnel) ou Team / Enterprise Cloud (dépôt d'une organisation) ; elles ne sont pas disponibles en offre gratuite. Cette phrase vient du fichier source de la documentation, pas de la page publiée : **à confirmer par un essai réel** (tâche 10.7). (page GitHub « About rulesets »)
- **Administrateurs** : tout administrateur du dépôt ou propriétaire de l'organisation peut désactiver ou modifier la règle. La garantie est donc « sauf action volontaire d'un administrateur », **constatable après coup** (onglet « Rule Insights », historique des versions de la règle, journal d'audit de l'organisation) mais **pas empêchable**. (page GitHub « Managing rulesets for a repository »)
- **Non tranché par la documentation, à vérifier par un essai réel** (tâche 10.7) : que « Restrict updates » bloque aussi la modification d'un fichier dans l'interface web et par l'API, et la fusion d'une demande de fusion ; qu'un acteur exempté échappe aussi aux règles d'envoi par chemin. (page GitHub « Available rules for rulesets »)
- **Identité de la passerelle, trois options** (question T8) :
  - (a) **jeton à permissions fines d'un compte technique**, exempté par une équipe réduite à ce seul compte ; une exemption « par un rôle » exempterait tous les détenteurs de ce rôle, pas seulement la passerelle : l'option (a) ne tient donc que par une équipe réduite au seul compte technique ; durée du jeton de 1 à 366 jours ;
  - (b) **application GitHub** (« GitHub App ») exemptée nommément, permission « Contents: Read and write », installée sur ce seul dépôt : c'est l'option qui exempte le moins de monde ; son jeton expire au bout d'une heure et se régénère avec la clé privée de l'application ;
  - (c) **clé de déploiement** : SSH seulement, incompatible avec le HTTPS par lequel la passerelle parle à josh et à GitHub.

## 11. Écarts avec les documents existants

- **`docs/permissions-spec.md`** : `files:`, `push_mode` et `history_on_grant` refusés quelle que soit leur valeur ; `.permissions` en `version: 2` seulement ; principaux en minuscules ; `@all` intégré et `all.yaml` refusé ; nouveau `.org/agents.yaml` ; `.org/` modifiable par les seuls super-admins et clé `owners` des groupes refusée (contre §2, qui donne aux propriétaires la gestion de leurs membres) ; un agent n'est membre d'aucun groupe ; visibilité de `.org/` fixée ; visibilité définie commit par commit ; contrôles revus (section 9) ; refus de push rendus dans le protocole Git (`remote: git-acl: refusé : …`) et non en HTTP 403, avec un seul code pour toute écriture non autorisée ; garde-fou n°4 assoupli (décision n°4).
- **`docs/permissions.schema.json`** : accepte majuscules, `version: 1`, `files`, `push_mode`, `history_on_grant`, `owners` ; le MVP en est un sous-ensemble strict. Vérifier `brain/` migré contre lui est une tâche (10.2), pas une exigence.
- **`docs/architecture.md`** : josh-proxy en processus local au lieu de `josh-core` embarqué ; la syntaxe `:rev(<=M2:empty)[::bob.md]` est refusée par josh, la forme retenue est celle de la section 7 ; `:rev` ne peut pas être dans une composition ; plus de front-end web embarqué au MVP ; la passerelle filtre elle-même la liste des références.
- **`docs/protocol.md`** : `--filter=blob:none` n'est pas pris en charge (le serveur l'ignore) ; pas de relance automatique du push ; pas de branches distantes `feat/bob` ni de projection de branches ; la purge « déclenchée sur signal serveur » est impossible, seule la documentation de la commande de purge est livrée ; le volume d'un fetch après révocation (4 objets, 356 octets) ne vaut que pour un petit dépôt et une période d'accès récente : quand le dossier retiré était lisible depuis le début, la copie retélécharge presque toute sa vue (scénario 22, section 7) ; après un nouvel octroi, un clone d'une période antérieure doit être refait.
- **Limites chiffrées** : les seuils de `docs/roadmap.md`, `docs/architecture.md` et `README.md` (dépôt visé < 200 Mo, cache persistant au-delà d'environ 1 Go ou 20 000 commits, délais de démarrage) sont des hypothèses de performance à mesurer, pas des limites imposées ; les seules limites imposées aux utilisateurs sont celles de GitHub (D26), plus 64 Kio par fichier de droits (D27).
- **`docs/roadmap.md`** : `explain`, écran admin et `files:` sortent de la phase 1 ; avec le fournisseur `oidc`, 6 variables obligatoires et 3 facultatives (`PORT`, `IDENTITY_PROVIDER`, `OIDC_ISSUER`) au lieu de 5, et 2 obligatoires seulement avec `dev` ; renommage des variables (`GITHUB_REPO` → `UPSTREAM_REPO_URL`, `GITHUB_TOKEN` → `UPSTREAM_TOKEN`, `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` → `OIDC_CLIENT_ID` / `OIDC_CLIENT_SECRET`) ; **critère Go / No-Go assoupli** : les tests 2 (démarrage à froid sur Cloud Run) et 3 (concurrence) ne bloquent plus le MVP, la condition devient la tâche 1.
- **`README.md`** : mêmes points (variables, `josh-core`, `--filter=blob:none`, interface web).
- **`brain/company-brain/SKILL.md`** : cite `rh/grille-salaires.md` et `push_mode: pr` ; mis à jour avec la migration de `brain/`.
- **`tests/idp/`** : le banc configure les destinataires par `OIDC_AUDIENCES` (avec un client « ligne de commande » `gitacl-cli`), les agents par `OIDC_SERVICE_ACCOUNTS`, et la tolérance d'horloge par variable ; le MVP fixe les destinataires à `OIDC_CLIENT_ID` + `PUBLIC_URL`, lit les agents dans `.org/agents.yaml` et fixe les durées. Le banc devra suivre (tâche 5.6). Il reste le banc du seul fournisseur `oidc` ; sa phrase « aucun mode test » vaut pour ce fournisseur, la règle produit étant amendée par D32.
- **Identité dans `README.md`, `docs/architecture.md`, `docs/protocol.md`** : la connexion OIDC avec Google Workspace y est la seule identité ; au MVP, c'est le fournisseur `oidc` d'une brique interchangeable, à côté du fournisseur `dev` (D31, D32). Une note de renvoi y est ajoutée.

## 12. Questions pour la réunion

Ce qui est une mesure ou une preuve à faire n'est pas une question : c'est dans `tasks.md` (montage du push : tâche 1 ; coût d'un push et démarrage à froid : 1.6 et 8.7 ; taille de filtre acceptée par josh : 6.7 et 6.8 ; mémoire d'un push de 2 Gio : 7.7 ; pushs simultanés : 7.5 ; clones qui échouent sur un dépôt très actif : 6.6 ; commits signés : 2.8 ; montée de version de josh : 2.9 ; essai réel de la règle de branche GitHub : 10.7).

### À trancher

| # | Question | Option A | Option B | Recommandation |
|---|---|---|---|---|
| T1 | Coupure dans le temps à l'octroi | la garder : un nouveau lecteur ne voit rien d'antérieur à son droit. Conséquence : environ la moitié de la complexité du MVP (périodes, historique linéaire imposé, états invalides, historique réécrit chez les lecteurs quand on restreint, déplacements masqués) | « donner un droit montre tout l'historique » du dossier. Conséquence : MVP nettement plus simple, mais tout ce qui a été écrit avant l'octroi devient lisible | **A** : c'est la promesse centrale, et elle est prouvée faisable (scénarios 06, 07, 13, 14, 20, 21). B reste le premier levier si le MVP doit rétrécir |
| T2 | Langage de la passerelle (Rust évoqué dans l'échange du 9/12/2026, à confirmer) | Rust. Conséquence : binaire unique, voie ouverte vers `josh-core` (la bibliothèque de josh), déjà inscrit dans `brain/dev/choix-tech.md` | Go ou Node. Conséquence : plus rapide à écrire (Node a servi au banc d'identité), mais `josh-core` exigerait plus tard une réécriture | **A**, Rust |
| T6 | Dépôt amont réel du premier déploiement | migrer un dépôt existant par le seul commit de migration (section 10, « Dépôt déjà utilisé »). Conséquence : son historique antérieur à la migration est invisible pour tous (D12), `.org/` compris, sauf si T9 en décide autrement | partir d'un dépôt neuf au lancement. Conséquence : rien d'invisible ni de trompeur ; l'ancien dépôt reste archivé à part | **désigner le dépôt** ; B si l'historique ancien n'apporte rien, puisqu'il serait invisible de toute façon. `brain/` n'est qu'un jeu de données d'exemple rangé dans ce dépôt |
| T7 | `web/` (application Next.js publiée sur Vercel), `site/` et `examples/` | supprimer `web/` et retirer ou protéger son déploiement public, supprimer `examples/company-repo/`, mettre `site/` à jour ou le supprimer (décisions n°6 et 7, option A) | garder `web/` comme second service. Conséquence : deux déploiements, et une interface qui décrit un format différent du MVP | **A**. **À trancher par Étienne, plus tard** (consigne d'Antoine du 9/12/2026) ; le sort du déploiement Vercel en fait partie |
| T8 | Identité de la passerelle côté GitHub, seule exemptée de la règle de branche (D30, section 10) | (b) application GitHub exemptée nommément, installée sur ce seul dépôt, permission « Contents: Read and write ». Conséquence : la variable `UPSTREAM_TOKEN` serait remplacée par l'identifiant de l'application, l'identifiant de son installation et sa clé privée, et la passerelle renouvellerait en mémoire le jeton d'une heure | (a) jeton à permissions fines d'un compte technique, exempté par une équipe réduite à ce seul compte (une exemption par un rôle exempterait tous les détenteurs de ce rôle). Conséquence : configuration actuelle inchangée, mais un compte de plus à gérer et un jeton de 1 à 366 jours à renouveler à la main. (c) clé de déploiement : écartée, SSH seulement | **(b)** : c'est l'option qui exempte le moins de monde. Tant que T8 n'est pas tranchée, la configuration spécifiée reste `UPSTREAM_TOKEN` |
| T9 | Historique antérieur à la migration d'un dépôt déjà utilisé (question posée à Antoine le 9/12/2026) | le garder invisible à travers la passerelle (règle actuelle, D12). Conséquence : rien de l'ancien historique ne peut fuir ; il reste lisible sur GitHub par les seuls super-admins | appliquer les premiers droits valides à tout l'historique antérieur. Conséquence : on garde l'historique, mais un contenu sensible supprimé avant la migration redevient lisible par tous ceux qui lisent son dossier, et un historique ancien avec des fusions entre en jeu (coupure dans le temps non sûre, refus 503 possible) | **A**, règle actuelle, tant qu'Antoine ne choisit pas B ; ne change rien à la spécification |
| T10 | Forme technique de la brique d'identité (« plugin ») ; les interlocuteurs de l'échange du 9/12/2026 ne savaient pas encore quelle forme lui donner. Trois options : (1) **fournisseurs intégrés à l'image**, derrière une interface interne du code, choisis par configuration ; en ajouter un = contribuer du code au projet ; (2) **fournisseur « appel externe »** : la passerelle envoie le jeton à une adresse HTTPS configurée par celui qui déploie, qui répond l'identité ; chacun écrit la vérification dans le langage de son choix sans toucher au proxy ; (3) **code chargé dynamiquement** (bibliothèque ou module chargé au démarrage) | (1). Conséquence : pas de saut réseau ni de panne supplémentaire ; mais chaque nouveau fournisseur passe par le projet | (2). Coûts : latence à chaque requête Git ; la passerelle dépend de la disponibilité de ce service ; il faut un cache des réponses, donc une durée de validité pendant laquelle une identité retirée reste acceptée ; il faut sécuriser le canal (https, authentification de la passerelle auprès du service, réponse jamais prise d'un tiers). (3) : plus lourd à sécuriser (code tiers dans le processus qui détient le jeton amont) et à distribuer (une version par plateforme) | **(1) pour le MVP** (`oidc` et `dev` intégrés) ; **(2) comme étape suivante** : l'interface de la capacité `identite` est écrite pour la permettre sans changement (entrée : le jeton seul ; sortie : identité ou refus ; aucun accès au dépôt, D33). (3) non recommandée |
| T11 | Garde-fou supplémentaire du fournisseur `dev` (proposition, pas une exigence) | avec `dev`, refuser toute requête arrivée à travers un relais, reconnue à la présence d'un en-tête de transfert (`X-Forwarded-For` ou `Forwarded`, que les répartiteurs de charge et proxys inverses ajoutent). Conséquence : un déploiement hébergé derrière un répartiteur de charge (Cloud Run, Fly) est bloqué de fait ; ne protège pas d'une exposition directe sans relais | s'en tenir aux garde-fous exigés (jamais par défaut, valeur explicite, avertissement, documentation) | **A**, à faire valider : peu coûteux, et il ferme le cas le plus probable d'exposition par erreur, un déploiement sur une plateforme d'hébergement |
| T12 | Périmètre de la CLI avec `oidc` (principe de la CLI acté le 9/12/2026) | la CLI ouvre la page de connexion de la passerelle et la personne colle le jeton dans la CLI. Conséquence : aucun changement d'identité côté passerelle ; reconnexion manuelle toutes les heures | la CLI mène elle-même la connexion navigateur (client OAuth « application de bureau », comme `gitacl-cli` du banc) et renouvelle le jeton. Conséquence : un second destinataire accepté par le contrôle 7, un renouvellement à spécifier | **A au MVP**, B à étudier ensuite ; à trancher aussi : stockage du jeton (fichier protégé ou trousseau du système) et `whoami` sans appel à la passerelle |

T10, T11 et T12 viennent de l'échange d'architecture du 9/12/2026. La question T5 (limites chiffrées) est tranchée : limites calquées sur celles de GitHub, décision D26 ; les numéros sont gardés pour ne pas casser les renvois.

### Tranché le 9/12/2026 (Antoine)

- **T3** (état des droits invalide au milieu de l'historique) : sorti des questions. Le cas ne peut plus arriver par la passerelle (le contrôle du push refuse tout fichier de droits invalide) ni, avec la règle de branche (D30), directement sur GitHub. L'option A recommandée (« transparent », D12) reste le comportement spécifié, comme défense de second rang si un administrateur lève la règle.
- **T4** (groupe `@all`) : option A validée (D6).
- **Limite 1, forme « commit mixte fait directement sur GitHub »** : refusée (« c'est pas possible ça ») ; avec D30, cette forme n'est plus qu'un cas résiduel. La limite revient sous une autre forme, à confirmer (« En attente » ci-dessous).
- **Limite 6** (commits directs sur GitHub hors de tout contrôle) : acceptée ; avec D30 elle ne vaut plus que pour le cas résiduel d'une levée volontaire de la règle par un administrateur (section 7).
- **Limite 2** (fichier déplacé vers un dossier fermé) : refusée ; anciennes versions masquées (D28, D29).
- **Limites 4 et 5** (contenu déjà cloné, nom caché devinable par qui écrit) : acceptées.
- **En attente** : limite 3 (restreindre un dossier réécrit l'historique chez ses anciens lecteurs ; ce point figurait jusqu'ici parmi les choix « à acter sans débat ») : chiffres du scénario 22 inscrits (section 7), acceptation d'Antoine attendue. Nouvelle limite résiduelle « déplacement non détecté » (section 7) : à confirmer par Antoine. Limite 1 sous sa forme de fonctionnement normal, « message d'un commit devenu mixte » après une restriction ou un déplacement (section 7) : à confirmer par Antoine. Nouvelle limite 8, « la disparition d'un fichier déplacé révèle qu'il existe encore » (section 7) : à confirmer par Antoine. Choix de l'orchestrateur à signaler : arrêt du démarrage en `dev` si une variable `OIDC_*` est présente ; documentation de `dev` qui vise les dépôts contenant des données réelles ou sensibles plutôt que tout dépôt GitHub réel.

### À acter sans débat

- **Propriétaires de groupe retirés** : seuls les super-admins modifient `.org/` (D8) ; à réintroduire en phase 2 s'ils deviennent un goulot.
- **Agents** : préfixe `agent-`, jamais dans `@all` ni dans un groupe, droits donnés par leur identifiant (D7).
- **Auteur d'un commit** non comparé à la personne qui pousse : le journal fait foi.
- **Commits signés** : rien n'est garanti au MVP (tâche 2.8).
- **Email réattribué après un départ** : retirer la personne de `.org/` à son départ ; ensuite, table identifiant ↔ identifiant Google permanent.
- **Identités externes ou second domaine** : reportés à un format `version: 3`.
- **Pas de relance automatique** d'un push refusé pour cause de concurrence (D13).
- **Montée de version de josh-proxy** seulement après un passage vert du banc strict (tâche 2.9) ; **montée de version de git** dans l'image testée de la même façon (tâche 2.11).
- **Go MVP sous condition de la tâche 1** (décision n°8).

## 13. Traçabilité

« À écrire » : aucun test existant ne couvre l'exigence. `p0-NN` renvoie à `tests/phase0/scenarios/NN-…` (22 scénarios) ; `idp n` aux cas de `tests/idp/cases.mjs`. **josh** : ce que le scénario prouve sur josh-proxy seul, sans passerelle (c'est soit le moyen que la passerelle utilisera, soit la faille qu'elle doit fermer). **passerelle** : ce qui reste à construire et à tester dans la passerelle ; tant que ce test n'existe pas, l'exigence n'est pas prouvée.

| Capacité | Exigence | Test existant |
|---|---|---|
| format-permissions | Fichiers de droits reconnus ; Règles YAML communes ; Taille d'un fichier de droits limitée ; Types stricts ; Champs d'un fichier .permissions ; Clés non prises en charge au MVP ; Principaux et rôles ; Groupe intégré @all ; Fichier .org/admins.yaml ; Fichiers de groupe ; Fichier .org/agents.yaml | à écrire (tests unitaires du validateur) |
| format-permissions | Fichiers de droits invalides à la tête de main | à écrire (bout en bout) |
| resolution-droits | Algorithme de résolution ; Ordre des rôles et rôle le plus fort ; Aucun accès par défaut ; Coupure de l'héritage ; Appartenance aux groupes ; Super-admins ; Droits sur les fichiers .permissions ; Droits sur .org ; Dossier sans admin local ; Ensemble des lecteurs d'un chemin ; Lecteurs inclus dans ceux d'un autre chemin | à écrire (tests unitaires sur `brain/` migré) |
| resolution-droits | Un seul état de référence par requête ; Cache de droits indexé par la tête | à écrire (bout en bout ; fréquence des échecs : tâche 6.6) |
| identite | Interface de la brique d'identité ; Forme de l'identité rendue ; Agents reconnus par le cœur ; Jeton invisible du reste du produit | à écrire (tests de conformité à l'interface, tâche E.5) ; agents : idp 15, 20, 27 avec la table lue dans une variable |
| identite | Choix du fournisseur d'identité ; Fournisseur dev, le jeton est l'identifiant ; Fournisseur dev jamais implicite ; Fournisseur dev signalé ; Fournisseur dev documenté comme dangereux | à écrire (tests du fournisseur `dev`, tâches E.3, E.4, E.7) |
| identite | Seule preuve d'identité acceptée (fournisseur oidc) | à écrire (jeton d'accès) |
| identite | Contrôle de l'émetteur (fournisseur oidc) | idp 24, 25 ; émetteur injoignable : à écrire |
| identite | Clés publiques du fournisseur (fournisseur oidc) | idp 16, 21, 22 |
| identite | Algorithme et signature (fournisseur oidc) | idp 17, 18, 19, 23 |
| identite | Émetteur et destinataire du jeton (fournisseur oidc) | idp 11, 12, 13 |
| identite | Dates du jeton (fournisseur oidc) | idp 8, 9, 10, 28 |
| identite | Nonce de la connexion navigateur (fournisseur oidc) | idp 14 |
| identite | Email présent et vérifié (fournisseur oidc) | idp 5, 6 ; email en majuscules mis en minuscules : à écrire (tâche 5.6) |
| identite | Reconnaissance d'un agent (fournisseur oidc) | idp 4, 15, 20, 27 (table lue dans une variable, à adapter à `.org/agents.yaml`) ; compte personnel déclaré : à écrire |
| identite | Jeton d'un agent (fournisseur oidc) | à écrire (faux fournisseur seulement) |
| identite | Reconnaissance d'une personne (fournisseur oidc) | idp 1, 3, 7 ; idp 2 à adapter (il passe par le second client `gitacl-cli`, que le MVP n'accepte plus, tâche 5.6) ; préfixe `agent-` : à écrire |
| identite | Jeton présenté par git | idp 27 à 29 ; idp 26 à adapter (client `gitacl-cli`, tâche 5.6) |
| identite | Page de connexion (fournisseur oidc) | idp 1 (parcours côté fournisseur) ; page : à écrire |
| identite | Cookie de connexion (fournisseur oidc) | à écrire |
| identite | Jeton non révocable et renouvellement manuel (fournisseur oidc) | à écrire |
| vue-filtree | Adresse unique du dépôt | p0-10 (filtre dans l'adresse refusé par la passerelle de démonstration) ; LFS : à écrire |
| vue-filtree | Branche main seule | josh : p0-16 (toutes les branches et étiquettes servies à travers une vue ; fuite d'une branche non fusionnée malgré la coupure ; `@refs/heads/main` limite la lecture), p0-18 (l'adresse épinglée n'annonce qu'une référence) ; passerelle : liste des références et refus d'une autre référence, à écrire |
| vue-filtree | Règle de visibilité | p0-06 (octroi), p0-13 (dernière période seulement), p0-21 (masquage d'un ancien chemin), filtres écrits à la main ; calcul automatique et cas suppression, renommage, ouverture : à écrire (tâche 2.5) |
| vue-filtree | Contenu de la vue | p0-01, p0-02, p0-03, p0-14, p0-15, p0-17, p0-20 (chemin caché sans barre finale : mêmes vues et mêmes identifiants) |
| vue-filtree | Commit mixte visible en entier | p0-03 (observation) ; p0-21 (commit devenu mixte après un déplacement, message visible : observation) |
| vue-filtree | Vue servie cohérente avec le calcul des droits | josh : p0-18 (vue d'un commit amont précis par l'adresse épinglée, même si `main` a avancé), p0-20 (avec coupure dans le temps : mêmes identifiants, avance rapide) ; passerelle : relais par l'adresse épinglée, à écrire (tâches 1.2, 1.5) |
| vue-filtree | Aucun objet obtenu par son identifiant | p0-12 |
| vue-filtree | États des droits invalides dans l'historique | à écrire |
| vue-filtree | Avance rapide à l'octroi | p0-06, p0-14 |
| vue-filtree | Révocation | p0-08 ; p0-22 (restriction d'un dossier présent depuis le début : mise à jour forcée, volume reçu ; mesure) ; à travers la passerelle : à écrire |
| vue-filtree | Réalignement d'une copie après une réécriture | p0-22 (réalignement sans commit local, avec `pull --rebase`, avec correctif ; nettoyage du disque) ; documentation : à écrire (tâche 10.4) |
| vue-filtree | Nouvel octroi après une révocation | p0-13 (clone d'une période antérieure refusé, « Diverging branches ») |
| vue-filtree | Limite de la révocation sur le poste client | p0-08 (observation) |
| vue-filtree | Fichier déplacé vers un chemin invisible | josh : p0-21 (déplacement simple, fichier recréé, combinaison avec un octroi et ordre des bornes, deux fichiers, dossier écrit fichier par fichier depuis la commande de détection, vue d'agent composée, réorganisation interne à un dossier caché sans effet sur l'identifiant de tête, copie existante, détection) ; chaîne, homonyme antérieur, dossier d'arrivée fermé plus tard, dépôt déjà utilisé avec renommage et fusion avant la migration, calcul automatique : à écrire (tâche 2.10) |
| vue-filtree | Déplacement non détecté | p0-21 (détection : renommage avec modification, suppression puis ajout, copie puis suppression non détectés) ; vue : à écrire (tâche 2.10) |
| vue-filtree | Historique linéaire exigé pour la coupure | p0-06 (constat de la fuite) ; refus 503, et fusion antérieure à la migration sans refus : à écrire (tâche 2.10) |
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
| controle-push | Tout ou rien ; Un seul motif par chemin ; Dépôt temporaire isolé ; Historique linéaire ; Droits requis pour écrire ; Nom caché devinable par qui écrit dans le dossier ; Validation des fichiers de droits modifiés ; Mêmes lecteurs pour tous les chemins d'un commit ; Motif des lecteurs différents sans fuite ; Commit fait uniquement de déplacements (josh : p0-21, `git mv` poussé à travers une vue, arrivé dans le dépôt amont comme un renommage exact seul ; passerelle : à écrire) ; Refus du dépôt amont ; Messages sans fuite ; Taille d'un fichier limitée comme sur GitHub ; Taille d'un push limitée comme sur GitHub ; Gros fichiers et Git LFS non pris en charge ; Auteurs non contrôlés | à écrire (seuils réels de GitHub : tâche 7.8) |
| image-deployable | josh-proxy durci | josh : p0-12 (configuration du banc) ; dans l'image : à écrire |
| image-deployable | Entretien du dépôt interne de josh | josh : p0-19 (échec au 17e push, à 34 paquets ; regroupement à chaud vérifié, mêmes identifiants ; `repack -a -d` sans `--cruft` corrompt) ; passerelle : entretien automatique et plus de 40 pushs de suite sur une instance, à écrire (tâche 8.5) |
| image-deployable | Regroupement jamais simultané d'un push | josh : p0-19 (regroupement à chaud pendant des clones seulement) ; pendant des pushs : à écrire (tâche 7.5) |
| image-deployable | Aucun état durable | p0-09, p0-11 (josh seul) ; avec la passerelle : à écrire |
| image-deployable | Jeton amont confiné | p0-10 (passerelle de démonstration) ; à écrire pour la vraie passerelle |
| image-deployable | Contenu de l'image (dont la version de git épinglée) ; Processus non privilégié ; Un seul port exposé ; Variables obligatoires ; Variables facultatives ; Erreur de configuration contre panne de réseau ; Point de contrôle de vie ; Point de contrôle de disponibilité ; Adresses servies ; Aucune mise en cache des réponses ; Journal minimal | à écrire |
| image-deployable | Écriture sur main réservée à la passerelle ; Ordre de mise en service ; Procédure de secours sur le dépôt amont | à écrire (essai réel sur un dépôt GitHub : tâche 10.7) |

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
| Écriture directe sur GitHub (administrateur qui lève la règle de branche) | contourne tous les contrôles : commits mixtes, fusions, fichiers invalides | règle de branche obligatoire (D30, prérequis n° 1) ; levée seulement par la procédure de secours, constatable après coup dans GitHub ; défense de second rang : D12, fichier invalide à la tête → 503, fusion après une borne → 503 ; vérification de la règle au démarrage à étudier (tâche 10.8) |
| La règle de branche ne bloque pas tout (interface web, API, fusion d'une demande de fusion) ou exige une offre payante | écriture directe possible malgré le prérequis, ou prérequis impossible sur l'offre gratuite | essai réel sur un dépôt GitHub avant la mise en service (tâche 10.7) |
| Contenu déjà cloné après révocation | reste sur le poste | documenté ; bacs à sable jetables pour les agents |
| Message d'un commit devenu mixte après une restriction ou un déplacement, ou fait hors passerelle (cas résiduel) | visible par tous ceux qui lisent encore l'un de ses chemins | limite à faire accepter (section 7) ; règle de branche (D30) ; contrôle au push pour tout ce qui passe par la passerelle, aux lecteurs du moment |
| Le filtre s'allonge avec chaque fichier sorti d'un dossier qu'une identité lit vers un chemin qu'elle ne lit pas (un dossier de mille fichiers = mille chemins, pour tout l'historique) ; une réorganisation interne à un dossier fermé n'ajoute rien | au-delà de la longueur d'adresse acceptée par josh-proxy, vue indisponible (503) pour les identités concernées | mesure (tâche 6.8) ; pas de compactage par dossier au MVP ; à défaut, compactage ou `josh-core` ensuite |
| Bornes de `:rev` mal triées par l'algorithme | fuite d'anciennes versions d'un fichier déplacé, ou de contenu antérieur à un octroi (scénario 21) | tri obligatoire dans l'ordre de l'historique (section 7) ; tests de la tâche 2.10 |
| La chaîne de filtre grossit avec les octrois | opérations plus lentes pour une personne qui a reçu beaucoup de droits successifs ; au-delà de ce que josh accepte, vue indisponible (503) pour elle | aucun plafond fixe (D26) ; mesure (tâche 6.7) ; alerte dans le journal au-delà d'un seuil ; `josh-core` ensuite |
| Sans plafond, un admin de dossier fait grossir le filtre de toutes les personnes en créant beaucoup de dossiers à droits propres, qui comptent pour tout l'historique | lectures plus lentes pour tous, voire vue indisponible (503) | mesure du plafond technique de josh (tâche 6.7) ; surveillance du nombre de dossiers à droits propres et de la longueur des filtres ; alerte dans le journal au-delà d'un seuil, sans refus |
| Push de près de 2 Gio (limite de GitHub) reçu dans `/tmp`, en mémoire sur Cloud Run | instance saturée, pushs ou lectures simultanés en échec | aucun octet stocké au-delà de 2 Gio ; mémoire et dossier temporaire dimensionnés (prérequis n° 7, tâche 7.7) ; refus le plus tôt possible pendant la réception (objectif, section 3) |
| Jeton d'identité d'une heure (`oidc`) | friction (reconnexion toutes les heures) | page de connexion au MVP ; CLI construite en premier (étape E), renouvellement du jeton par la CLI : question T12 |
| Fournisseur `dev` actif sur une instance joignable par d'autres | n'importe qui prend n'importe quelle identité, super-admin compris, et lit ou écrit tout | jamais par défaut ni par repli, valeur exacte exigée, avertissement au démarrage et dans le journal, documentation (D32, capacité `identite`) ; refus des requêtes relayées à décider (T11) |
| Fournisseur « appel externe » (T10, option 2) mal sécurisé, plus tard | un tiers qui répond à la place du service choisit l'identité | hors MVP ; canal https authentifié et durée de cache bornée à spécifier avant de l'ouvrir |
| Jeton de service avec écriture sur tout le dépôt, seule identité exemptée de la règle de branche | une instance compromise peut tout lire et écrire, y compris réécrire `main` en contournant les contrôles | droits minimaux (un seul dépôt), jamais journalisé ni transmis, josh-proxy jamais exposé ; jeton d'une heure si T8 retient l'application GitHub |
| Changement de comportement de josh-proxy à une montée de version | fuite ou panne silencieuse | version épinglée par digest ; banc rejoué avec `STRICT_OBSERVATIONS=1` avant toute montée |
| Changement de la détection des renommages à une montée de version de git | déplacements trouvés ou appariés autrement, donc identifiants de vue changés (mise à jour forcée chez des lecteurs) ou masquage manqué | version de git épinglée dans l'image ; montée testée comme une opération à part (tâche 2.11) |
| Performances sur Cloud Run non mesurées | démarrage à froid ou push trop lents | mesure dédiée (tâche 8.7) ; seuils de `docs/roadmap.md` |
| Email réattribué | la nouvelle personne hérite des droits | retirer de `.org/` au départ ; table `sub` ensuite |
| Faute de frappe dans `.org/admins.yaml` | plus aucun super-admin réel | correction directe sur GitHub par un administrateur du dépôt GitHub, selon la procédure de secours (section 10) |
