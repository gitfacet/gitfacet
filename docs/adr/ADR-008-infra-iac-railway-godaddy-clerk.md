# ADR-008 — Infrastructure déclarative : OpenTofu, Railway, DNS GoDaddy et Clerk

**Statut :** acceptée, 10 décembre 2026. Mise en œuvre par les PR #29, #30, #31 et #45 (`infra/`, `cd-e2e-live`, `cd-saas`, image `gitfacet-saas`). Complète [ADR-004](ADR-004-packaging-docker-railway.md) : la démo garde le même principe (dossier `dist/release/` déployé par `railway up`), mais change de projet, d'adresse et de chaîne.

## Contexte

Jusqu'ici, la démo tournait dans un projet Railway `gitfacet-demo` réglé à la main, dans l'espace personnel, avec trois secrets GitHub propres à ce projet (`RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID`). Le SaaS demande plus : deux environnements (préproduction et production), un site `web`, une base Postgres, des domaines `gitfacet.com`, un fournisseur d'identité réglé de la même façon partout et une GitHub App. Tout régler à la main ferait dériver les environnements l'un de l'autre et rendrait tout retour arrière incertain.

Plan détaillé : [`infra-iac-cicd-blueprint.md`](../design/infra-iac-cicd-blueprint.md) ; topologie SaaS : [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §3.6 ; arbitrages : [`wave2-reconciliation.md`](../design/wave2-reconciliation.md).

## Décision

1. **OpenTofu `1.13.11` décrit toute l'infrastructure.** OpenTofu lit des fichiers qui décrivent l'infrastructure voulue et la crée ou la corrige. La version est figée dans [`infra/versions.tofu.env`](../../infra/versions.tofu.env), lue par les workflows. Il faut au moins la version 1.11, la première qui n'écrit jamais les variables secrètes dans l'état (le fichier où OpenTofu note ce qu'il a créé). Trois racines, chacune appliquée d'un bloc : `infra/envs/oss-demo`, `infra/envs/staging`, `infra/envs/prod`.
2. **État dans Postgres, sur Railway.** L'état est stocké par le stockage Postgres intégré à OpenTofu (`backend "pg"`), dans une base du projet Railway dédié `gitfacet-tfstate`, un schéma par racine (`oss_demo`, `staging`, `prod`). Le projet et la base sont créés par [`infra/bootstrap/create-tfstate-db.sh`](../../infra/bootstrap/create-tfstate-db.sh) (« chercher, sinon créer » ; mode `--print-only` pour les plans). L'adresse de la base se déduit du jeton Railway : aucun nouveau secret. Le verrou est un verrou Postgres qui tombe seul si la connexion se coupe. L'état n'est pas chiffré, volontairement : ce qu'il contient est déjà lisible par quiconque a accès à l'espace Railway.
3. **Isolation dans l'espace de travail Railway `Git Facet`.** Tout (état, démo, SaaS) vit dans cet espace dédié, piloté par un jeton d'espace de travail (`RAILWAY_API_TOKEN`). Les identifiants de projet, d'environnement et de service ne sont plus des secrets : [`infra/scripts/railway-ids.sh`](../../infra/scripts/railway-ids.sh) les retrouve par leur nom à chaque exécution.
4. **Deux fournisseurs Railway dans le même module** (un fournisseur est le greffon qui parle à un service donné) :
   - `lachieh/railway`, épinglé à la version exacte `0.1.0`, pour projets, environnements, services, base, volume et variables : il range chaque réglage dans **un** environnement, ce qui permet une image différente en préproduction et en production ;
   - `terraform-community-providers/railway` pour les seuls domaines personnalisés : c'est le seul qui rend les enregistrements DNS à créer (cible du CNAME et TXT de preuve de propriété).
5. **DNS GoDaddy par l'API v3, via `Mastercard/restapi`.** Aucun fournisseur GoDaddy ne parle l'API v3 avec un jeton `Bearer` ; un fournisseur REST générique est donc branché sur `https://api.godaddy.com/v3/domains`. GoDaddy refuse un CNAME (alias vers un autre nom) sur la racine `@` et n'a pas de type `ALIAS` : `gitfacet.com` sans sous-domaine ne peut pas pointer vers Railway. Le module `dns` refuse un CNAME sur `@` ; le plan de production s'arrête là tant que ce point n'est pas tranché (issue #25). Les sous-domaines (`git`, `staging`, `git-staging`, `demo`) ne sont pas concernés.
6. **Clerk comme fournisseur d'identité hébergé.** Clerk prouve qui est l'utilisateur par le protocole OIDC (norme de connexion qui délivre un jeton d'identité signé). Le client OAuth de la CLI, `gfct-<env>`, est **public** (sans secret, car installé sur les postes) et créé par `clerk_oauth_application`. Ce fournisseur n'envoie ni la liste des adresses de retour ni l'obligation de PKCE (protection contre le vol du code de connexion) : [`infra/scripts/clerk-oauth-app-ensure.sh`](../../infra/scripts/clerk-oauth-app-ensure.sh) les pose ensuite (`pkce_required: true`, `redirect_uris: ["http://127.0.0.1/callback"]`), relit le client et échoue si l'un diffère. L'instance Clerk de test sert la démo et la préproduction ; la production aura sa propre instance.
7. **SaaS : deux services Railway et Postgres** (décision D6 du plan SaaS). `gateway` (image `dist/Dockerfile.saas`, volume `/cache/josh`, `git.gitfacet.com`) et `web` (image `web/Dockerfile`, `gitfacet.com`), plus une base Postgres gérée. La passerelle n'a **jamais** accès à Postgres ni à la clé privée de la GitHub App : elle demande un jeton GitHub limité à un dépôt à `web` par le réseau privé (`POST /api/internal/repo-token`, secret partagé `INTERNAL_API_SECRET`). `DATABASE_URL` n'est donné qu'à `web`. Préproduction et production sont deux environnements Railway du même projet `gitfacet-saas`, chacun avec ses secrets et sa GitHub App.
8. **Démo open source migrée vers `gitfacet-oss-demo`** (`https://demo.gitfacet.com`), décrite par `infra/envs/oss-demo`. Elle sert le dépôt `gitfacet/e2e-tenant-a` (variable `demo_github_repo`). Le jeton GitHub de la démo n'est pas géré par OpenTofu (posé une fois à la main, conservé). La démo refuse de démarrer sans `OIDC_ORG_ID` ni `ORG_DOMAIN` ([ADR-009](ADR-009-securite-durcissement-et-saas-pool.md), SEC-02).
9. **Dépôts de test déterministes dans l'organisation GitHub `gitfacet`.** `gitfacet/git-acl-cd-e2e` pour le test de bout en bout de l'image OSS, `gitfacet/e2e-tenant-a` et `gitfacet/e2e-tenant-b` pour le test à deux locataires du SaaS. Chaque exécution les remet dans un état connu par un push forcé, sous verrou, avec une remise à zéro finale même en cas d'échec.
10. **Chaînes de livraison.**
    - Image OSS : `ci → cd-dist → cd-e2e-live → cd-railway`. GitHub n'enchaîne pas plus de trois workflows par `workflow_run` (déclenchement à la fin d'un autre workflow) : la vérification après déploiement (`tests/e2e/smoke-deployed.sh`) est donc une étape de `cd-railway`. Le déploiement n'a lieu que si le test sur le vrai GitHub a réussi.
    - SaaS : `cd-saas` construit les images, les pousse sur le registre privé GHCR, puis déploie par `tofu apply` avec l'**empreinte exacte** de chaque image (`…@sha256:…`, identifiant qui ne change jamais pour un contenu donné). La même empreinte de passerelle validée en préproduction est promue en production. Revenir en arrière = réappliquer les empreintes précédentes. Interrupteur : rien ne se passe tant que la variable de dépôt `SAAS_CD_ENABLED` ne vaut pas `true`.
    - `infra-ci` : formatage, validation, `trivy config`, essai à blanc contre de faux Railway/GoDaddy/Clerk, puis plan de chaque racine sur chaque demande de fusion.

## Conséquences

- Les secrets `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` deviennent inutiles après la migration ; `cd-railway` garde un repli sur eux tant qu'ils existent. L'ancien projet `gitfacet-demo` se supprime selon la liste du plan d'infrastructure (§4.4).
- `lachieh/railway` n'a qu'une version publiée : version exacte, fichier de verrouillage versionné, plan à chaque demande de fusion.
- Railway n'empêche pas deux applications simultanées : verrou d'état et groupes de concurrence des workflows y suppléent.
- La production web sur `gitfacet.com` reste bloquée par l'issue #25 ; l'activation de la production (instance Clerk de production, `GHCR_PULL_TOKEN`, GitHub App, `SAAS_CD_ENABLED`, suppression de l'ancien projet `gitfacet-demo`) est suivie dans l'issue #27.
- Une durée de cache DNS de 600 s au moins chez GoDaddy : une correction DNS met jusqu'à 10 minutes à se voir.

## Alternatives écartées

- **Fournisseur GoDaddy existant (`CruGlobal/godaddy`)** : API v1 et couple clé/secret, pas l'API v3 avec jeton.
- **Un seul fournisseur Railway** : l'un ne rend pas les enregistrements DNS, l'autre applique les réglages d'un service à tous les environnements.
- **État OpenTofu chiffré** : ajoute un secret à gérer sans réduire l'exposition tant que la base reste dans l'espace `Git Facet`.
- **Un seul service SaaS** (ticket #13) : la clé privée de la GitHub App et la base seraient dans le processus exposé aux clients Git.
- **Image du site partagée entre environnements** : Next.js fige la clé publique Clerk à la construction ; le site est construit une fois par environnement, la passerelle une seule fois.

## Références

- [`infra-iac-cicd-blueprint.md`](../design/infra-iac-cicd-blueprint.md), [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §3.6, [`wave2-reconciliation.md`](../design/wave2-reconciliation.md)
- [`infra/README.md`](../../infra/README.md), [`infra/envs/oss-demo/main.tf`](../../infra/envs/oss-demo/main.tf)
- Workflows : [`cd-dist.yml`](../../.github/workflows/cd-dist.yml), [`cd-e2e-live.yml`](../../.github/workflows/cd-e2e-live.yml), [`cd-railway.yml`](../../.github/workflows/cd-railway.yml), [`cd-saas.yml`](../../.github/workflows/cd-saas.yml), [`infra-ci.yml`](../../.github/workflows/infra-ci.yml)
- Issues #13, #25, #27
