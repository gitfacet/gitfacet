## ADDED Requirements

Termes : un « espace de travail » est l'unité de facturation du SaaS, qui regroupe les dépôts d'une organisation Clerk ; son identifiant est donné par le plan de contrôle `web`. La « réserve de josh » est l'ensemble des processus josh-proxy que la passerelle SaaS lance elle-même, un par espace de travail actif. Un « bail » est l'autorisation, tenue pendant une opération Git, d'utiliser le josh-proxy d'un espace de travail.

### Requirement: Un josh-proxy par espace de travail actif
La passerelle SaaS MUST lancer elle-même un josh-proxy par espace de travail actif, au premier bail seulement, avec son propre dossier `<JOSH_POOL_CACHE_DIR>/<identifiant>` (mode 0700). Deux baux simultanés pour un même espace de travail SHALL ne provoquer qu'un seul lancement. Un identifiant d'espace de travail non conforme à `^[a-z0-9][a-z0-9-]{0,63}$` MUST être refusé sans rien lancer.

#### Scenario: premier bail
- **GIVEN** aucun josh-proxy ne tourne
- **WHEN** alice clone le dépôt de l'espace de travail A
- **THEN** un seul josh-proxy démarre, avec le dossier de A, et le clone réussit

#### Scenario: chemins piégés (M04)
- **WHEN** alice demande des chemins contenant `@`, `:`, `~`, `%2e%2e`, `..` ou trois segments
- **THEN** chaque réponse est 404, le plan de contrôle ne reçoit aucun appel et aucun josh-proxy ne démarre

### Requirement: Lancement durci
Chaque josh-proxy MUST être lancé par `<JOSH_PROXY_BIN> --local <dossier> --remote <JOSH_REMOTE> --port <port> --gc --require-auth`, dans son propre groupe de processus, avec un environnement vidé puis reconstruit : `PATH`, `HOME`, `RUST_LOG`, et les réglages Git `uploadpack.allowAnySHA1InWant`, `uploadpack.allowReachableSHA1InWant`, `uploadpack.allowTipSHA1InWant` à `false`, `http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`. Aucune variable secrète MUST NOT lui être transmise. Le durcissement SHALL être vérifié par la passerelle à la première utilisation de chaque processus.

#### Scenario: environnement d'un josh-proxy
- **GIVEN** la passerelle a reçu `INTERNAL_API_SECRET` et des variables OIDC
- **WHEN** elle lance un josh-proxy
- **THEN** l'environnement du processus ne contient que `PATH`, `HOME`, `RUST_LOG` et les réglages `GIT_CONFIG_*`, et aucun secret

### Requirement: Ports en rotation
Chaque lancement MUST prendre le port libre suivant de la plage de 64 ports qui commence à `JOSH_POOL_BASE_PORT`, en tournant, et jamais le port d'un josh-proxy connu de la réserve. Un port est libre si personne n'y écoute et si une écoute sans réutilisation d'adresse y est possible (le port d'un josh arrêté reste pris une minute environ). Si aucun port de la plage n'est libre, la passerelle MUST écrire une `ALERTE` et mettre l'emplacement de côté 60 s.

#### Scenario: reprise immédiate d'un emplacement
- **GIVEN** `JOSH_POOL_MAX_WORKERS=1` et le josh-proxy de A vient de servir un clone
- **WHEN** bob clone B, puis alice clone A
- **THEN** les trois clones réussissent, chacun sur un port différent du précédent

### Requirement: Nombre maximal de processus
Au plus `JOSH_POOL_MAX_WORKERS` josh-proxy MUST tourner en même temps (1 à 64, défaut 1, 4 dans l'image SaaS). Sans emplacement libre, la passerelle SHALL arrêter le josh-proxy sans bail en cours le plus anciennement utilisé et reprendre son emplacement. Si tous ont un bail, elle SHALL attendre une libération pendant `JOSH_POOL_ACQUIRE_TIMEOUT_SECS` (défaut 20), puis répondre 503 avec `Retry-After: 5`.

#### Scenario: un seul emplacement (M08)
- **GIVEN** `JOSH_POOL_MAX_WORKERS=1`
- **WHEN** on enchaîne des opérations sur A, puis B, puis A
- **THEN** les trois réussissent et jamais plus d'un josh-proxy ne tourne

### Requirement: Arrêt sur inactivité
Un josh-proxy sans bail depuis `JOSH_POOL_IDLE_SECS` (défaut 600) MUST être arrêté : signal d'arrêt à son groupe, puis arrêt forcé après `JOSH_POOL_STOP_GRACE_SECS`. Un josh-proxy qui a un bail MUST NOT être arrêté. Son dossier SHALL rester sur disque, et ses processus fils SHALL être ramassés (aucun processus zombie).

#### Scenario: inactivité (M07)
- **GIVEN** `JOSH_POOL_IDLE_SECS=3`
- **WHEN** alice clone A, puis on attend 6 s, puis elle clone A de nouveau
- **THEN** aucun josh-proxy ni processus zombie ne reste après l'attente, le dossier de A existe toujours et le second clone réussit

### Requirement: Nettoyage du disque
Toutes les 60 s, la passerelle MUST mesurer l'occupation du volume qui porte `JOSH_POOL_CACHE_DIR`. Au-dessus de `JOSH_POOL_DISK_HIGH_PCT` (défaut 80), elle SHALL supprimer les dossiers d'espaces de travail du plus anciennement utilisé au plus récent (date de `.gitfacet-last-used`), en ignorant ceux qui ont un bail, jusqu'à repasser sous `JOSH_POOL_DISK_LOW_PCT` (défaut 60). Chaque dossier est d'abord renommé en `.trash-<id>-<horodatage>` sous exclusivité, puis supprimé en tâche de fond. Au-dessus de `JOSH_POOL_DISK_CRITICAL_PCT` (défaut 95), toute demande pour un espace de travail sans dossier MUST recevoir 503 et une `ALERTE` SHALL être écrite. Au démarrage, les dossiers `.trash-*` MUST être supprimés.

#### Scenario: disque au seuil critique
- **GIVEN** le volume est occupé à 96 % et l'espace de travail C n'a pas de dossier
- **WHEN** une personne de C clone
- **THEN** la réponse est 503, une ligne `ALERTE` est écrite, et les espaces de travail qui ont déjà un dossier restent servis

### Requirement: Entretien des paquets par espace de travail
Chaque bail MUST passer par `PackMaintenance` pour son espace de travail : le regroupement des paquets d'un espace de travail SHALL ne bloquer ni ne toucher aucun autre espace de travail.

#### Scenario: regroupement isolé (M09)
- **GIVEN** `JOSH_POOL_MAX_WORKERS=2` et `GITACL_REPACK_SOFT_PACKS=6`
- **WHEN** alice remplit A jusqu'au seuil pendant que bob clone B en boucle
- **THEN** un regroupement est journalisé pour A seulement, le nombre de paquets de A baisse, aucune opération de B n'échoue ni n'attend, et les fichiers de paquet de B ne sont pas touchés

### Requirement: Disponibilité de la réserve
La réserve SHALL être prête si son dossier racine est accessible en écriture, si `JOSH_PROXY_BIN` est exécutable et si l'occupation du disque est sous le seuil critique. Aucun josh-proxy n'a besoin de tourner pour que `/ready` réponde 200.

#### Scenario: binaire absent
- **GIVEN** `JOSH_PROXY_BIN` désigne un fichier absent
- **WHEN** on appelle `/ready`
- **THEN** la réponse est 503
