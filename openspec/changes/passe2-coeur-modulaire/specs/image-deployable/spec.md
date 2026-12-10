## MODIFIED Requirements

### Requirement: Entretien du dépôt interne de josh
Quand le dossier local de josh-proxy lui est donné (`GITACL_JOSH_DIR`, posé par `entrypoint.sh` en mode tout-en-un), la passerelle MUST compter les fichiers de paquet du dépôt interne de josh à la fin de chaque opération et les regrouper à chaud dès qu'ils atteignent `GITACL_REPACK_SOFT_PACKS` (défaut 20), sans arrêter josh ni changer les identifiants des vues, par la commande vérifiée citée dans `tests/phase0/README.md` (`git repack -d -n -l --cruft --no-write-bitmap-index`, miroir déclaré en réserve d'objets). `git repack -a -d` sans `--cruft`, qui supprime les objets sans référence, MUST NOT être lancé : il corrompt ce dépôt. À partir de `GITACL_REPACK_HARD_PACKS` (défaut 28), toute nouvelle opération MUST attendre la fin du regroupement, 30 s au plus, puis recevoir HTTP 503 avec `Retry-After: 5`, et `/ready` MUST répondre 503. Un regroupement en échec ou plus long que `GITACL_REPACK_TIMEOUT_SECS` (défaut 120) MUST être arrêté et journalisé (`ALERTE entretien`), sans repli sur une autre commande. Chaque regroupement SHALL écrire une ligne de journal (paquets avant, après, durée). Sans `GITACL_JOSH_DIR` (josh dans un autre conteneur), la passerelle n'entretient rien et l'écrit au démarrage ; josh-proxy garde alors son option `--gc`.

#### Scenario: seuil de regroupement
- **GIVEN** le dépôt interne de josh compte 19 fichiers de paquet
- **WHEN** un clone en ajoute un vingtième
- **THEN** la passerelle lance le regroupement, et le nombre de fichiers de paquet redescend

#### Scenario: longue série de pushs sur une instance
- **GIVEN** une instance tout-en-un neuve
- **WHEN** on enchaîne 45 pushs acceptables et 45 clones à travers la passerelle sur cette même instance (`tests/e2e/run-endurance.sh`)
- **THEN** tous réussissent, jamais plus de 28 fichiers de paquet ne sont observés, au moins un regroupement est journalisé, et l'erreur de josh-proxy `The slotmap turned out to be too small with 32 entries` n'apparaît pas

#### Scenario: regroupement sans effet sur les vues (19)
- **GIVEN** le dépôt interne de josh dépasse le seuil et des clones sont en cours
- **WHEN** la passerelle lance le regroupement
- **THEN** les clones en cours réussissent, les têtes des vues gardent leurs identifiants et le push suivant réussit

#### Scenario: josh externe
- **GIVEN** `GITACL_JOSH_URL` désigne un josh-proxy d'un autre conteneur et `GITACL_JOSH_DIR` est absent
- **WHEN** la passerelle démarre
- **THEN** elle écrit un avertissement « aucun entretien des paquets de josh » et sert normalement

### Requirement: Regroupement jamais simultané d'un push
Le regroupement du dépôt interne de josh-proxy et le traitement d'un push MUST s'exclure mutuellement par espace de travail, par un verrou lecteurs/écrivain : chaque push le tient en mode partagé pendant tout son traitement, le regroupement le prend en mode exclusif ; il attend la fin des pushs en cours, et les pushs suivants attendent la fin du regroupement. Les clones, fetchs et lectures de règles MUST NOT prendre ce verrou sous le seuil dur : le regroupement à chaud pendant des clones est le cas vérifié en phase 0 (scénario 19).

#### Scenario: push arrivé pendant un regroupement
- **GIVEN** la passerelle a lancé un regroupement
- **WHEN** le push autorisé de bob arrive
- **THEN** il attend la fin du regroupement, puis réussit

#### Scenario: clone pendant un regroupement
- **GIVEN** la passerelle a lancé un regroupement et le dépôt interne compte moins de 28 fichiers de paquet
- **WHEN** alice clone
- **THEN** le clone n'attend pas le regroupement et réussit

#### Scenario: pushs simultanés autour d'un regroupement
- **GIVEN** une instance dont le dépôt interne de josh compte 19 fichiers de paquet
- **WHEN** dix personnes poussent en même temps des changements autorisés sur des dossiers différents
- **THEN** aucun push n'échoue à cause du regroupement : chacun est accepté ou refusé avec le code `amont` parce que `main` a changé

### Requirement: Variables facultatives
L'instance SHALL accepter `GITACL_LISTEN` (adresse d'écoute, défaut `0.0.0.0:8080`), `GITACL_BRANCH` (défaut `main`), `GITACL_JOSH_URL` (josh-proxy local, défaut `http://127.0.0.1:8000`), `GITACL_JOSH_DIR` (dossier local de josh, posé par `entrypoint.sh`), `GITACL_REPACK_SOFT_PACKS`, `GITACL_REPACK_HARD_PACKS`, `GITACL_REPACK_TIMEOUT_SECS` (entretien, défauts 20, 28, 120), `GITACL_STATE_DIR` (dossier de travail temporaire), `GITACL_UPSTREAM_USER` (défaut `x-access-token`), `UPSTREAM_BACKEND` (`github` ou `local-git`, défaut `github`), `IDENTITY_PROVIDER` (`oidc` ou `dev`, défaut `oidc`) et, avec `oidc` seulement : `OIDC_ORG_ID` (n'accepter que les jetons de cette organisation, Clerk), `OIDC_USER_CLAIM` (revendication qui donne le nom, défaut `email`), `OIDC_CLI_CLIENT_ID` (client OAuth public de la CLI `gfct`, annoncé par la découverte), `OIDC_CLI_CLIENT_SECRET` (secret non confidentiel d'un client « application de bureau », publié tel quel) et `PUBLIC_URL` (adresse publique, champ `resource` de la découverte). Avec `dev`, toute variable `OIDC_*` ou `ORG_DOMAIN` MUST arrêter le démarrage (capacité `identite`). Un module choisi par variable mais absent de l'image MUST arrêter le démarrage avec le message `module absent de cette image : <nom>`.

#### Scenario: variable OIDC_* refusée en dev
- **GIVEN** `IDENTITY_PROVIDER=dev` et `OIDC_ISSUER=https://accounts.google.com` défini
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et un message qui cite `OIDC_ISSUER`

#### Scenario: client CLI annoncé
- **GIVEN** `IDENTITY_PROVIDER=oidc` et `OIDC_CLI_CLIENT_ID=gfct-cli`
- **WHEN** on appelle `GET /.well-known/oauth-protected-resource`
- **THEN** la réponse contient `gitfacet_cli_client_id` égal à `gfct-cli` (capacité `identite`)
