## MODIFIED Requirements

### Requirement: Interface de la brique d'identité
Pour chaque requête Git, la passerelle SHALL poser une seule question à la brique d'identité, avec pour seules entrées le nom d'utilisateur et le mot de passe HTTP Basic, **avant** de chercher le dépôt servi. La brique MUST rendre une seule de trois réponses : une personne, un refus (HTTP 401 avec `WWW-Authenticate: Basic`), ou « indisponible » (HTTP 503 **sans** `WWW-Authenticate`, sans repli vers un autre fournisseur). Une personne SHALL avoir deux champs : `person`, le nom utilisé dans les fichiers de droits (exigence « Forme de l'identité rendue »), et `external_subject`, un identifiant stable chez le fournisseur (`sub` en `oidc`, le nom lui-même en `dev`). La brique MUST NOT décider d'aucun droit ni lire le dépôt : groupes, `@all` et super-admins restent dans le cœur. Le motif d'un refus va au journal, jamais au client.

#### Scenario: refus de la brique (L01, L02)
- **WHEN** une requête arrive sans en-tête `Authorization`, ou avec un identifiant invalide
- **THEN** la passerelle répond HTTP 401 avec `WWW-Authenticate: Basic`, et le cœur ne lit ni les droits ni la vue

#### Scenario: anonyme sur un dépôt non servi
- **WHEN** une requête sans `Authorization` vise un dépôt que la passerelle ne sert pas
- **THEN** la réponse est HTTP 401, octet pour octet la même que pour le dépôt servi, et le dépôt n'est pas recherché

#### Scenario: fournisseur d'identité en panne, jeton gardé
- **GIVEN** le fournisseur `oidc` est actif et l'adresse des clés publiques de l'émetteur ne répond plus au moment où la brique doit les recharger
- **WHEN** alice lance `git fetch` avec un jeton bien formé
- **THEN** la passerelle répond HTTP 503 sans `WWW-Authenticate` ; `git` n'efface pas le jeton enregistré (il ne le fait qu'après un 401)

### Requirement: Contrôles du jeton (fournisseur oidc)
Un jeton MUST être refusé (HTTP 401) sauf si tous ces contrôles réussissent : algorithme RS256 seul (`none` et HMAC refusés) ; signature valide pour la clé désignée ; `iss` égal à l'émetteur ; `aud` unique et présent dans `OIDC_AUDIENCES` ; `exp` non dépassé de plus de 60 s ; `iat` pas dans le futur de plus de 60 s ; durée de vie `exp - iat` d'au plus `OIDC_MAX_LIFETIME_SECS` (défaut `3600` s / 1 h) ; `sub` non vide, de 255 octets au plus, sans caractère de contrôle ; si `OIDC_ORG_ID` est défini, `org_id` égal à cette valeur. `OIDC_USER_CLAIM` (défaut `email`) SHALL choisir la revendication qui donne `person` : avec `email`, la partie avant `@` de l'adresse, en minuscules ; avec un autre nom (par exemple `preferred_username`), la valeur de cette revendication, en minuscules. Le résultat est soumis à l'exigence « Forme de l'identité rendue ». Les contrôles `email` présent, `email_verified` vrai, `hd` égal à `ORG_DOMAIN` s'il est présent et email du domaine `ORG_DOMAIN` MUST s'appliquer quand la revendication choisie est `email` ou quand `ORG_DOMAIN` est défini. `external_subject` SHALL valoir `sub`.

#### Scenario: identité valide
- **WHEN** alice présente un jeton dont `email` vaut `Alice@acme.test`, `email_verified` vrai, avec `ORG_DOMAIN=acme.test`
- **THEN** son identité est `alice`, d'identifiant stable la valeur de `sub`

#### Scenario: nom d'utilisateur Clerk
- **GIVEN** `OIDC_USER_CLAIM=preferred_username` et `OIDC_ORG_ID=org_acme`, sans `ORG_DOMAIN`
- **WHEN** un jeton valide d'`org_acme` porte `preferred_username` = `Alice.M`
- **THEN** son identité est `alice.m`

#### Scenario: jetons refusés
- **WHEN** un jeton signé `alg: none`, un jeton expiré depuis 5 minutes, un jeton dont `aud` vaut `[client-cli, autre-appli]`, un jeton sans `sub`, ou un jeton d'un email `alice@acme-labs.test` est présenté
- **THEN** chacun est refusé avec HTTP 401

#### Scenario: organisation Clerk étrangère
- **GIVEN** `OIDC_ORG_ID=org_acme`
- **WHEN** un jeton valide dont `org_id` vaut `org_autre` est présenté
- **THEN** il est refusé avec HTTP 401

### Requirement: Découverte pour la CLI (RFC 9728)
Avec le fournisseur `oidc`, `GET /.well-known/oauth-protected-resource` SHALL répondre sans authentification un document JSON qui contient `resource` (l'adresse publique de la passerelle, `PUBLIC_URL`, jamais déduite de la requête), `authorization_servers` (`[OIDC_ISSUER]`) et, s'ils sont configurés, `gitfacet_cli_client_id` (`OIDC_CLI_CLIENT_ID`, client OAuth public de la CLI) et `gitfacet_cli_client_secret` (`OIDC_CLI_CLIENT_SECRET`, seulement pour un client « application de bureau » dont le secret n'est pas confidentiel). Le client de la CLI MUST figurer parmi les destinataires acceptés, puisque le jeton qu'il obtient porte `aud` = son identifiant. Avec `dev`, cette adresse MUST répondre HTTP 404.

#### Scenario: découverte en oidc
- **GIVEN** `OIDC_ISSUER=https://clerk.acme.test`, `OIDC_CLI_CLIENT_ID=gfct-cli`, `PUBLIC_URL=https://git.acme.test`
- **WHEN** la CLI appelle `GET https://git.acme.test/.well-known/oauth-protected-resource`
- **THEN** la réponse contient `resource` = `https://git.acme.test`, `authorization_servers` = `["https://clerk.acme.test"]` et `gitfacet_cli_client_id` = `gfct-cli`

#### Scenario: pas de découverte en dev
- **GIVEN** `IDENTITY_PROVIDER=dev`
- **WHEN** on appelle `GET /.well-known/oauth-protected-resource`
- **THEN** la réponse est HTTP 404
