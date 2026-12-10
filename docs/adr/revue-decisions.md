# Revue des décisions — GitFacet (ADR-001 à ADR-010)

État au 10 décembre 2026. Ce document résume toutes les décisions prises, puis liste ce qui reste à trancher ou à faire par une personne. Il peut être copié tel quel dans une issue GitHub « Revue des décisions ». Le détail et les raisons sont dans chaque fiche de [`docs/adr/`](README.md).

## 1. Décisions prises

Dix fiches, regroupées en cinq thèmes.

### 1.1 Droits et contrôle du push

| Fiche | Décision principale |
|---|---|
| [ADR-001](ADR-001-modele-acl.md) | Droits par dossier seulement ; `files:`, `push_mode`, `history_on_grant`, `owners` refusés au push ; `@all` = toute personne authentifiée ; `.org/` réservé aux super-admins ; pas de comptes `agent-*`. |
| [ADR-002](ADR-002-controle-push.md) | Refus de push sans fuite (jamais de chemin caché cité), priorité stricte des codes, tout ou rien, sous-dossier caché préservé lors d'une suppression, une seule branche `main`, historique linéaire. |
| [ADR-006](ADR-006-revue-pr1.md) | Les 8 points de la revue de la PR #1 : 6 tranchés, le point 5 (format des identités) reste ouvert, le point 6 (interface web) est tranché par ADR-008. |

### 1.2 Architecture de la passerelle

| Fiche | Décision principale |
|---|---|
| [ADR-003](ADR-003-architecture-modulaire.md) | Un cœur sans entrée-sortie et des modules injectables, choisis au démarrage ; le cœur ne voit jamais un jeton. |
| [ADR-007](ADR-007-pipeline-multi-locataire.md) | Ordre fixe d'une requête : chemin → identité → dépôt → josh → droits ; un anonyme reçoit `401` sans que le dépôt soit cherché ; entretien de josh par espace de travail. |

### 1.3 Identité

| Fiche | Décision principale |
|---|---|
| [ADR-005](ADR-005-authentification-duale.md) | Deux fournisseurs : `oidc` (production) et `dev` (bancs seulement, jamais implicite) ; connexion par `gfct auth login` avec PKCE ; pas de page de connexion sur la passerelle. |
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | OIDC fermé par défaut (`ORG_DOMAIN` ou `OIDC_ORG_ID` obligatoire, sauf SaaS qui délègue l'appartenance à `web`) ; jetons d'1 h par défaut ; CLI `gfct` durcie. |

### 1.4 Déploiement et infrastructure

| Fiche | Décision principale |
|---|---|
| [ADR-004](ADR-004-packaging-docker-railway.md) | Une image générique, déployée sur Railway depuis `dist/release/` ; banc E2E hermétique séparé. Le point « aucune image publique » est remplacé par ADR-010 pour l'image open source. |
| [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md) | OpenTofu `1.13.11`, état dans Postgres (`gitfacet-tfstate`), espace Railway `Git Facet` ; deux fournisseurs Railway ; DNS GoDaddy v3 ; Clerk avec client CLI public et PKCE ; SaaS en deux services (`gateway` sans accès à Postgres ni à la clé de la GitHub App, `web`) ; démo `demo.gitfacet.com` dans `gitfacet-oss-demo` ; chaîne `ci → cd-dist → cd-e2e-live → cd-railway` ; `cd-saas` déploie par empreinte exacte d'image. |
| [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md) | Cœur et CLI publiés sous licence MIT dans `gitfacet/gitfacet-server` par demande de fusion relue par une personne ; workflows publics sans secret sur les demandes de fusion ; publication seulement sur `main` ou étiquette, dans l'environnement protégé `release`. **Implémentation prévue.** |

### 1.5 Sécurité

| Fiche | Décision principale |
|---|---|
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | Corrections des 28 constats d'audit : chaîne de livraison protégée contre les copies du dépôt (`SEC-01`), actions épinglées, push sans greffe d'objet caché (`SEC-03`), limites de taille, de débit et de délais, route interne protégée et liaison de la GitHub App à double preuve, portes CI bloquantes (banc de 75 attaques). Pool de josh : 64 ports en rotation, `--require-auth`, aucun processus en root. |

## 2. Points ouverts et actions humaines

Trois issues et dix points du plan SaaS. Pour chaque point, un choix par défaut est appliqué en attendant.

### 2.1 Issues

| Issue | Sujet | Ce qu'il faut | Bloque |
|---|---|---|---|
| #25 | Domaine racine `gitfacet.com` | Choisir : zone DNS chez Cloudflare, ou site sur `www.gitfacet.com` (GoDaddy refuse un alias CNAME sur la racine). | Production du site |
| #26 | Arbitrages après l'audit | Choisir : format des identités en SaaS (`SEC-02`, O1) ; secret partagé renforcé ou requête signée, ou jetons émis par la passerelle (`SEC-07`) ; lien entre auteur des commits et identité (`SEC-26`) ; qui peut connecter des dépôts (O2) ; image minimale ou image josh sous analyse continue (`SEC-18`). Les choix par défaut sûrs sont déjà en place. | Rien : points non bloquants |
| #27 | Activation de la production | Créer l'instance Clerk de production et récupérer ses clés et enregistrements DNS ; créer `GHCR_PULL_TOKEN` ; créer la GitHub App (préproduction puis production) par `infra/github-app/create-app.sh`, après #25 ; passer `SAAS_CD_ENABLED` à `true` et protéger l'environnement `production` (validation humaine, selon l'offre GitHub) ; supprimer l'ancien projet `gitfacet-demo` après validation de `demo.gitfacet.com`. | Mise en service du SaaS |

### 2.2 Décisions du plan SaaS (choix par défaut appliqué)

| N° | Question | Choix par défaut |
|---|---|---|
| O1 | Identifiant des personnes en SaaS : partie avant `@` de l'adresse, ou nom d'utilisateur Clerk ? (reprend le point 5 d'ADR-006 ; suivi dans #26) | Adresse électronique |
| O2 | Qui peut connecter des dépôts : administrateurs de l'organisation Clerk, ou tout membre ? (suivi dans #26) | Administrateurs seulement |
| O3 | Modules SaaS livrés dans le dossier distribuable privé `dist/release/` ? | Oui (exclus du dépôt public, ADR-010) |
| O4 | Isoler les ports de josh des autres services Railway ? | Non en version 1 ; atténué par `--require-auth` |
| O5 | Effacer le cache de josh dès la désinstallation de la GitHub App ? | Non : effacé au nettoyage du disque |

### 2.3 Faits à vérifier en préproduction

| N° | Fait supposé | État |
|---|---|---|
| V1 | GitHub répond à `GET /user/memberships/orgs/<login>` avec le jeton utilisateur de l'App | À vérifier ; sinon ajouter la permission « Members : lecture » |
| V2 | À l'installation, GitHub renvoie `code`, `state` et `installation_id` | À vérifier ; le rattachement par choix couvre le cas contraire |
| V3 | Seule l'entrée publique de Railway ajoute `X-Forwarded-For` | Tranché : vérification retirée (Next.js ajoute cet en-tête lui-même) ; le secret partagé reste le contrôle |
| V4 | L'image josh contient un outil pour quitter `root` | Tranché : non ; `su-exec` installé dans l'image SaaS |
| V5 | Le miroir de josh reste sous 20 paquets en endurance | À constater ; relevé par le banc d'endurance |

### 2.4 Liste à cocher

- [ ] #25 — domaine racine
- [ ] #26 — arbitrages après l'audit
- [ ] #27 — activation de la production
- [ ] O1 à O5 — confirmer ou changer les choix par défaut
- [ ] V1, V2, V5 — constater en préproduction
- [ ] ADR-010 — créer `gitfacet/gitfacet-server`, l'environnement `release` et les jetons de publication
