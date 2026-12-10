## ADDED Requirements

Termes : le « plan de contrôle » est le service `web` du SaaS, qui sait quel dépôt GitHub appartient à quel espace de travail et quelle personne est membre de quelle organisation Clerk. Le « sujet » d'une personne est son identifiant Clerk (`user_…`). Le « jeton amont » d'un espace de travail est le jeton d'installation de la GitHub App, limité à un seul dépôt. Codes HTTP cités : 401 identifiants absents ou refusés, 403 droits insuffisants, 404 introuvable, 502 refus de l'amont, 503 service indisponible.

### Requirement: Résolution par le plan de contrôle
Pour chaque demande identifiée, la passerelle SaaS MUST normaliser le dépôt (deux segments, minuscules) et vérifier que le sujet de la personne valide `^user_[A-Za-z0-9]+$` ; sinon elle SHALL répondre comme pour un dépôt inconnu, sans appel réseau. Elle SHALL ensuite appeler `POST {GITFACET_CONTROL_URL}/api/internal/repo-token` avec `Authorization: Bearer <INTERNAL_API_SECRET>` et le corps `{"user_id", "repo", "refresh"}`, sauf si ses caches répondent (exigence suivante). Les réponses de `web` MUST être traitées ainsi :

| Réponse de `web` | Résultat |
|---|---|
| 200 (`workspace_id`, `repo` identique à la demande, `branch` valide, `token`, `expires_at`) | dépôt servi avec ce jeton |
| 403 | dépôt inconnu (404) et entrée négative en cache |
| 400 | dépôt inconnu (404) et ligne `error` au journal |
| 401 | indisponible (503) et `ALERTE` (secret partagé incohérent) |
| 503, délai dépassé, erreur réseau, réponse illisible | indisponible (503) |

`GITFACET_CONTROL_URL` MUST être une origine en https, sauf hôte en `.railway.internal`, hôte local ou `GITFACET_CONTROL_ALLOW_HTTP=1`. `INTERNAL_API_SECRET` MUST faire 32 caractères au moins, sinon la passerelle refuse de démarrer.

#### Scenario: chaque personne lit le dépôt de son organisation (M01)
- **GIVEN** alice est membre de l'organisation A, bob de l'organisation B
- **WHEN** alice clone le dépôt A et bob le dépôt B
- **THEN** les deux clones réussissent avec le contenu de leur dépôt, et rien de l'autre dépôt

#### Scenario: plan de contrôle arrêté (M12)
- **GIVEN** le plan de contrôle ne répond plus
- **WHEN** on appelle `/ready`, puis alice demande un dépôt absent des caches
- **THEN** `/ready` répond 503, et la demande reçoit 503, ni 401 ni 404

### Requirement: Caches en mémoire vive
La passerelle SaaS MUST tenir deux caches en mémoire vive seulement : les appartenances, par `(sujet, dépôt)`, 10 000 entrées au plus, pendant `GITFACET_MEMBERSHIP_TTL_SECS` (défaut 60, de 1 à 300) si positives et 10 s au plus si négatives ; les jetons amont, par `(espace de travail, dépôt)`, 2 000 entrées au plus, pendant le plus court de `GITFACET_TOKEN_TTL_SECS` (défaut 2700, 45 min au plus) et `expires_at` moins 5 min. Le cache des jetons MUST NOT être consulté sans appartenance positive fraîche. Deux demandes simultanées pour la même clé SHALL partager un seul appel réseau. Aucun jeton MUST NOT être écrit sur disque ni au journal, et le type qui le porte n'a pas de représentation textuelle.

#### Scenario: retrait d'un membre (M10)
- **GIVEN** `GITFACET_MEMBERSHIP_TTL_SECS=2` et alice lit le dépôt A
- **WHEN** alice est retirée de l'organisation A dans le plan de contrôle
- **THEN** alice reçoit 404 sur le dépôt A en 3 s au plus

#### Scenario: aucun jeton au journal
- **WHEN** le banc multi-locataire a joué tous ses scénarios
- **THEN** le journal de la passerelle ne contient ni `ghs_` ni `Bearer ` suivi d'un jeton

### Requirement: Jeton amont renouvelé après un refus
Quand josh rapporte un refus de l'amont (401 ou 403), la passerelle MUST répondre 502 (jamais 401, qui ferait effacer à `git` le jeton de la personne), retirer le jeton de l'espace de travail de son cache et demander le suivant avec `"refresh": true`.

#### Scenario: identifiants amont changés (M11)
- **GIVEN** les identifiants amont du dépôt A ont changé et la passerelle a encore l'ancien jeton en cache
- **WHEN** alice lance deux opérations sur A, le plan de contrôle fournissant le nouveau jeton sur demande de renouvellement
- **THEN** la première reçoit 502, le plan de contrôle reçoit ensuite une demande avec `"refresh": true`, et la seconde réussit

### Requirement: Isolation entre organisations
Un dépôt inconnu, d'une autre organisation, désactivé ou dont l'installation est suspendue MUST recevoir 404 avec le corps `git-acl: dépôt introuvable ou accès refusé`, avec un code, des en-têtes et un corps identiques dans tous ces cas. Sans identifiants, la réponse MUST être 401, identique quel que soit le dépôt demandé, et le plan de contrôle MUST NOT être appelé. Chaque dépôt amont MUST n'être lu qu'avec le jeton de son propre espace de travail, et aucune vue ne SHALL servir un objet d'un autre dépôt.

#### Scenario: dépôt d'une autre organisation (M02)
- **WHEN** alice demande le dépôt B, puis un dépôt qui n'existe pas
- **THEN** les deux réponses sont 404, avec code, en-têtes et corps identiques

#### Scenario: sans identifiants (M03)
- **WHEN** on demande sans identifiants le dépôt A, puis un dépôt inexistant
- **THEN** les deux réponses sont des 401 identiques, et le plan de contrôle n'a reçu aucun appel

#### Scenario: commit d'un autre dépôt (M05)
- **WHEN** bob demande sur le dépôt B le commit de tête du dépôt A
- **THEN** la demande est refusée et aucun objet de A n'est servi

#### Scenario: identifiants vus par l'amont (M06)
- **WHEN** alice a cloné A et bob a cloné B
- **THEN** le journal de l'amont montre que chaque dépôt n'a été lu qu'avec ses propres identifiants

### Requirement: Configuration multi-organisations
Le binaire `gitfacet-saas` MUST refuser de démarrer si `OIDC_ORG_ID` a une valeur (l'appartenance est vérifiée par le plan de contrôle, dépôt par dépôt), et si `IDENTITY_PROVIDER=dev` alors que l'image a été construite sans la fonctionnalité `identity-dev` (message `module absent de cette image : identity-dev`). Une variable obligatoire manquante MUST arrêter le démarrage avec un message qui la nomme, sans afficher de secret.

#### Scenario: image de production lancée en mode dev
- **WHEN** on lance `docker run --rm -e IDENTITY_PROVIDER=dev gitfacet-saas:test`
- **THEN** le conteneur s'arrête avec un code non nul et la sortie contient `module absent de cette image : identity-dev`
