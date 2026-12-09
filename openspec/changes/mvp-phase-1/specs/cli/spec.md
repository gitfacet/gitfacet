## Purpose

Définir le minimum que doit faire la CLI de git-acl, l'outil en ligne de commande installé sur le poste d'une personne ou dans le bac à sable d'un agent. La CLI est la troisième brique du produit et le premier livrable, construit avec le fournisseur d'identité `dev` (échange d'architecture du 9/12/2026). **Capacité proposée, à confirmer** : seuls le principe de la CLI, son rôle (se connecter à une passerelle désignée par son adresse, puis fournir le jeton à `git`) et l'ordre de construction sont actés ; le reste est proposé. Elle se limite à ce qui est acté ou nécessaire à la sécurité.

Ce qui est proposé : les noms de commandes (`gitacl login`, `gitacl logout`, `gitacl whoami`, `gitacl credential`), à confirmer ; le nom de produit GitFacet, retenu le 9/12/2026 (`docs/naming.md`), pourrait les changer. Ce qui reste ouvert (question T12 de `design.md`) : avec le fournisseur `oidc`, comment la CLI obtient et renouvelle le jeton, et comment elle établit l'identité affichée ; pour tous les fournisseurs, où elle garde le jeton (fichier protégé ou trousseau du système), comment elle sait qu'une passerelle utilise `dev` (option de la commande ou réponse de la passerelle, pour laquelle aucune adresse n'est prévue), et si une adresse en `http` est acceptée pour une instance `dev` locale.

Termes : la **passerelle** est le serveur git-acl ; son **adresse** est son adresse web de base, par exemple `https://git.acme.test`. Le **jeton** est ce que `git` présente comme mot de passe à la passerelle (capacité `identite`). Un **assistant d'identifiants** (*credential helper*) est un programme que `git` appelle pour obtenir un nom d'utilisateur et un mot de passe au lieu de les demander ; `git` l'appelle avec `get` pour obtenir un identifiant, `store` après un succès, et `erase` pour demander d'effacer un identifiant refusé ; à chaque appel, `git` lui donne le protocole (`https`), l'hôte et le port visés. Codes HTTP cités : 401 non authentifié, 503 service indisponible.

## ADDED Requirements

### Requirement: Connexion à une passerelle
La CLI SHALL permettre de se connecter à une passerelle désignée par son adresse (commande proposée : `gitacl login <adresse>`). La connexion MUST enregistrer le jeton à présenter à cette passerelle, rattaché à cette seule adresse, et remplacer le jeton déjà enregistré pour elle s'il y en a un. Elle MUST NOT modifier le jeton enregistré pour une autre passerelle.

#### Scenario: deux passerelles
- **GIVEN** alice est connectée à `https://git.acme.test`
- **WHEN** elle se connecte aussi à `https://git.autre.test`
- **THEN** la CLI garde un jeton pour chacune des deux adresses
- **AND** le jeton de `https://git.acme.test` est inchangé

### Requirement: Connexion en mode dev
Quand la passerelle utilise le fournisseur `dev` (capacité `identite`), la connexion SHALL demander l'identifiant choisi et l'enregistrer tel quel comme jeton, sans le modifier. Elle MUST NOT contacter de fournisseur d'identité, ni Google ni aucun autre.

#### Scenario: connexion de bob en dev
- **GIVEN** une passerelle en `dev` à l'adresse `https://dev.acme.test`
- **WHEN** bob se connecte et saisit `bob`
- **THEN** la CLI enregistre `bob` comme jeton pour cette adresse, sans aucune requête vers un fournisseur d'identité
- **AND** `git clone https://dev.acme.test/company-brain.git` réussit sans rien demander, avec l'identité `bob`

### Requirement: Jeton fourni à git pour la seule passerelle enregistrée
La CLI SHALL fournir le jeton à `git` comme assistant d'identifiants, déclaré pour l'adresse de la passerelle seulement, jamais comme assistant global. Appelée avec `get`, elle MUST rendre le jeton comme mot de passe seulement si le protocole, l'hôte et le port demandés sont exactement ceux d'une passerelle enregistrée ; sinon elle MUST ne rien rendre. Elle MUST NOT écrire le jeton dans la configuration de `git`.

#### Scenario: autre hôte
- **GIVEN** alice est connectée à `https://git.acme.test`
- **WHEN** `git` appelle la CLI avec `get` pour l'hôte `github.com`, ou pour `git.acme.test.evil.example`
- **THEN** la CLI ne rend aucun mot de passe et le jeton d'alice n'est envoyé à aucun de ces hôtes

#### Scenario: configuration de git
- **WHEN** alice se connecte à `https://git.acme.test`
- **THEN** la configuration de `git` déclare la CLI comme assistant pour `https://git.acme.test` seulement, et ne contient pas le jeton

### Requirement: Déconnexion et effacement du jeton
La déconnexion (commande proposée : `gitacl logout <adresse>`) SHALL effacer le jeton enregistré pour cette passerelle. Appelée par `git` avec `erase` pour cette passerelle, ce que `git` fait après un refus HTTP 401, la CLI MUST effacer ce jeton. Elle MUST NOT effacer de jeton sur toute autre réponse, en particulier HTTP 503 (passerelle ou fournisseur d'identité indisponible).

#### Scenario: jeton refusé
- **GIVEN** alice est connectée à une passerelle en `dev` avec le jeton `alice`
- **WHEN** la passerelle répond HTTP 401 à `git fetch`
- **THEN** `git` appelle la CLI avec `erase` et le jeton enregistré est effacé

#### Scenario: passerelle indisponible
- **GIVEN** alice est connectée à `https://git.acme.test`
- **WHEN** la passerelle répond HTTP 503 à `git fetch`
- **THEN** le jeton enregistré est inchangé, et le `git fetch` suivant le présente de nouveau

#### Scenario: déconnexion
- **WHEN** alice lance la déconnexion de `https://git.acme.test`
- **THEN** aucun jeton n'est plus enregistré pour cette adresse, et le jeton enregistré pour une autre passerelle est inchangé

### Requirement: Qui suis-je
La commande « qui suis-je » (proposée : `gitacl whoami <adresse>`) SHALL afficher l'adresse de la passerelle et l'identité enregistrée pour elle, ou dire qu'aucune n'est enregistrée. Avec `dev`, l'identité affichée est le jeton enregistré. Avec `oidc`, elle MUST NOT afficher le jeton lui-même ; la façon d'établir l'identité affichée est la question T12.

#### Scenario: whoami en dev
- **GIVEN** bob est connecté en `dev` à `https://dev.acme.test` avec `bob`
- **WHEN** il lance « qui suis-je » pour cette adresse
- **THEN** la CLI affiche `https://dev.acme.test` et `bob`

#### Scenario: pas de connexion
- **WHEN** zoé lance « qui suis-je » pour une adresse où elle n'est pas connectée
- **THEN** la CLI affiche qu'aucune identité n'est enregistrée pour cette adresse
