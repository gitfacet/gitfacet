## Why

La passe 2 découpe la passerelle en un cœur et des modules injectables ([ADR-003](../../../docs/adr/ADR-003-architecture-modulaire.md), [ADR-007](../../../docs/adr/ADR-007-pipeline-multi-locataire.md)) pour préparer le SaaS multi-locataire, et corrige trois défauts observés : le dépôt interne de josh-proxy sature au-delà de 32 paquets sous charge d'écriture (#16), tout refus d'écriture de l'amont conseille à tort `git pull --rebase` (#23), et le catalogue de scénarios décrit mal la variante « sans `@all` » (#17). Plan de référence : `docs/design/saas-multitenant-blueprint.md`, partie 1 (lot A).

## What Changes

- **Découpage (#22)** : `gitacl-core` (types, interfaces, cache des règles, entretien des paquets, lancement sûr de `git`), bibliothèque `gitacl_gateway` et binaire `git-acl-gateway`, six modules (`tenant-single`, `identity-dev`, `identity-oidc`, `upstream-github`, `upstream-local-git`, `policy-josh`). Nouvelle variable `UPSTREAM_BACKEND`.
- **Identité à deux champs** : `person` (nom des fichiers de droits) et `external_subject` (`sub` en OIDC) ; nouvelle variable `OIDC_USER_CLAIM` ; l'identité est vérifiée avant la recherche du dépôt.
- **Entretien des paquets (#16)** : la passerelle regroupe elle-même les paquets du dépôt interne de josh (seuils 20 et 28) ; la boucle shell de `dist/entrypoint.sh` disparaît ; `GITACL_JOSH_DIR` remplace `GITACL_JOSH_LOCAL_DIR` (encore lu).
- **Refus de l'amont (#23)** : quatre explications fixes selon la cause, toujours sous le code `amont`.
- **Catalogue (#17)** : formulation de la variante « sans `@all` » corrigée ; la fixture `examples/company-repo/` passe dans `server/crates/acl/tests/fixtures/`.

## Capabilities

### New Capabilities

Aucune.

### Modified Capabilities

- `controle-push` : refus du dépôt amont classé par cause.
- `identite` : interface à deux champs, `OIDC_USER_CLAIM`, ordre identification puis dépôt, origine de la découverte.
- `image-deployable` : entretien des paquets par la passerelle (seuils, exclusion des pushs seulement, josh externe), variables facultatives.

## Impact

- Code : `server/` (nouveaux crates), `dist/entrypoint.sh`, `dist/assemble.sh`, bancs `tests/e2e/` (`UPSTREAM_BACKEND=local-git`, nouveau `run-endurance.sh`), `.github/workflows/ci.yml` (jobs `e2e-endurance` et `e2e-multitenant`).
- Aucun changement pour `cli/` ni `web/`.
- Durcissement de sécurité (PR #32) inchangé.
