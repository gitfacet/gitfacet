# Documentation de git-acl (GitFacet)

The repository membership model is defined by [ADR-013](adr/ADR-013-strict-member-directory.md).

Point d'entrée de la documentation. Trois sources font foi, dans cet ordre :

1. **Comportement** : spécifications canoniques [`openspec/specs/`](../openspec/specs/README.md).
2. **Décisions et leurs raisons** : fiches [`docs/adr/`](adr/README.md).
3. **Architecture du code** : [`architecture-modules.md`](architecture-modules.md).

Tout ce qui est dans [`docs/archive/`](archive/README.md) est historique et ne fait plus foi.

## Index

| Document | Contenu |
|---|---|
| [`openspec/specs/`](../openspec/specs/README.md) | 8 capacités : format des droits, calcul des droits, vue filtrée, contrôle du push, identité, CLI, image déployable, banc E2E |
| [`adr/`](adr/README.md) | ADR-001 à ADR-006 : modèle de droits, push, modules, image et Railway, authentification, suite de la revue de la PR #1 |
| [`architecture-modules.md`](architecture-modules.md) | Composants du dépôt, interfaces Rust des modules injectables, assemblage, plan de la passe 2 |
| [`permissions.schema.json`](permissions.schema.json) | Schéma JSON d'un `.permissions` au format strict (pour l'aide à la saisie dans un éditeur) |
| [`josh-filtres.html`](josh-filtres.html) | Fonctionnement des filtres josh et lecture en deux passes, en schémas |
| [`naming.md`](naming.md) | Nom du produit (GitFacet) et concurrence |
| [`archive/`](archive/README.md) | Anciens documents de conception, avec ce qui les remplace |
| [`server/README.md`](../server/README.md) | Mode d'emploi de la passerelle : variables, lancement, durcissement de josh |
| [`cli/README.md`](../cli/README.md) | Mode d'emploi de `gfct` |
| [`tests/README.md`](../tests/README.md) | Bancs de test : Phase 0, fournisseur d'identité simulé, E2E |
| [`tests/e2e/SCENARIOS.md`](../tests/e2e/SCENARIOS.md) | Catalogue des 72 scénarios du banc E2E |

## État au 9 décembre 2026

| Sujet | État |
|---|---|
| Lecture filtrée (clone, fetch, pull) | En place : deux passes sur la même tête, coupure dans le temps, seule `main` annoncée |
| Identité | En place : `dev` (banc E2E) et `oidc` (Clerk, Google…), découverte pour la CLI |
| CLI `gfct` | `auth login` et assistant d'identifiants en place ; `logout`, `whoami` à faire |
| Format strict des droits | Spécifié (ADR-001) ; le parseur accepte encore l'ancien format, `@all` intégré à faire |
| Push | Spécifié (ADR-002) ; tout push répond 403 aujourd'hui |
| Image privée et Railway | Spécifiés (ADR-004) ; `dist/` et l'intégration continue en cours |
| Modules injectables | Spécifiés (ADR-003) ; déplacements de code en passe 2 |
| Interface web | Ouvert (ticket #11) |
