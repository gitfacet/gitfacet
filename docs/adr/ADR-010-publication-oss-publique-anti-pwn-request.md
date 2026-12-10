# ADR-010 — Publication open source dans `gitfacet/gitfacet-server`, protégée contre les demandes de fusion piégées

**Statut :** acceptée, 10 décembre 2026. **Implémentation prévue : pipeline de publication `gitfacet/gitfacet-server`.** Rien n'est encore construit : ni le dépôt public, ni `cd-public-pr.yml`, ni `verify-public-sync.sh`. Remplace le point 2 d'[ADR-004](ADR-004-packaging-docker-railway.md) (« image privée uniquement, aucun registre public ») pour l'image open source ; les images SaaS restent privées.

## Contexte

Le cœur de la passerelle et la CLI `gfct` doivent devenir open source (ticket #12), alors que le dépôt `eltonio450/git-acl` contient aussi le SaaS, l'infrastructure et l'audit de sécurité. Ouvrir ce dépôt tel quel publierait le code SaaS et les constats d'audit.

Un dépôt public reçoit des demandes de fusion de n'importe qui. Le constat `SEC-01` ([`audit-findings.md`](../security/audit-findings.md)) a montré comment une demande venant d'une copie du dépôt peut faire exécuter son code avec des droits d'écriture puis déployer en production : c'est une attaque dite *pwn request* (demande de fusion piégée). Les déclencheurs `pull_request_target` et `workflow_run` en sont la cause habituelle, car ils tournent avec les secrets et les droits du dépôt cible.

## Décision

1. **Un nouveau dépôt public, `gitfacet/gitfacet-server`, sous licence MIT.** Il reçoit uniquement le cœur open source (passerelle `git-acl-gateway`, ses modules OSS, `dist/Dockerfile` et son assemblage) et la CLI `gfct`. Sont **strictement exclus** : `tenant-saas`, `josh-pool`, `crates/saas`, `dist/Dockerfile.saas`, `dist/saas/`, `web/`, `infra/`, `docs/security/`. Le dépôt `eltonio450/git-acl` reste privé et reste la source.
2. **Synchronisation par demande de fusion, fusion humaine obligatoire.** Un workflow du dépôt privé, `cd-public-pr.yml`, prépare l'arbre open source et ouvre une demande de fusion sur le dépôt public. Son jeton n'a **aucun** droit d'écriture sur `.github/workflows/**` du dépôt public : les workflows publics ne changent que par une modification humaine. `main` est protégée sur le dépôt public ; une personne relit et fusionne chaque synchronisation.
3. **Workflow de contrôle public, `ci.yml`.** Déclenché uniquement par `pull_request` et `push`. `permissions: contents: read`. Aucun secret, aucun `environment:`. Jamais `pull_request_target` ni `workflow_run`. Une demande de fusion externe ne peut donc rien lire ni rien écrire d'autre que le résultat de ses propres tests.
4. **Workflow de publication public, `publish.yml`.** Déclenché uniquement par un `push` sur `main` ou sur une étiquette de version `v*.*.*`, donc jamais par une demande de fusion. Le travail de publication tourne dans l'environnement GitHub protégé `release`, seul à détenir `DOCKERHUB_TOKEN`. Droits : `packages: write` (image `ghcr.io/gitfacet/gitfacet-server` sur le registre de GitHub), `id-token: write` et `attestations: write` (attestations de provenance SLSA : preuve signée de quel commit et quel workflow ont produit l'image). L'image est aussi publiée sur Docker Hub.
5. **Contrôle d'alignement, côté dépôt privé.** `verify-public-sync.sh` tourne en fin de chaîne de livraison et à intervalle régulier. Il vérifie que le dépôt public et les images publiées sur GHCR et Docker Hub correspondent au dernier code open source du dépôt privé, et échoue sinon.

## Conséquences

- Le découpage en modules ([ADR-003](ADR-003-architecture-modulaire.md), [ADR-007](ADR-007-pipeline-multi-locataire.md)) rend l'extraction possible : le binaire OSS n'embarque déjà ni `tenant-saas` ni `josh-pool` (vérifié en CI). La liste d'exclusion doit rester alignée sur l'arborescence ; une exclusion oubliée publierait du code SaaS, d'où la relecture humaine et le contrôle d'alignement.
- Le point O3 du plan SaaS (« les modules SaaS sont-ils livrés dans `dist/release/` ? ») reste ouvert pour le dossier distribuable privé, mais il est tranché pour le dépôt public : non.
- Les fixtures de test (clés RSA de test signalées par `SEC-28`) partent dans le dépôt public : elles doivent rester déclarées comme exceptions des détecteurs de secrets.
- Restent à faire par Antoine avant la première publication : créer le dépôt public, protéger sa branche `main`, créer l'environnement `release` et le jeton Docker Hub, fournir un jeton de synchronisation sans droit sur les workflows publics.

## Alternatives écartées

- **Rendre public `eltonio450/git-acl`** : publierait le SaaS, l'infrastructure et l'audit, et exposerait `cd-dist`, `cd-railway` et `cd-saas` (déclenchés par `workflow_run`, porteurs de secrets) aux demandes de fusion externes.
- **Pousser directement sur `main` du dépôt public depuis le dépôt privé** : un jeton capable d'écrire sur `main` pourrait aussi modifier les workflows publics ; aucune relecture humaine avant publication.
- **`pull_request_target` pour donner un retour aux contributeurs** (commentaires, étiquettes) : il tourne avec les secrets du dépôt cible sur du code fourni par un inconnu.
- **Secrets de publication au niveau du dépôt** : lisibles par tout workflow ; l'environnement `release` les limite au seul travail de publication sur `main` ou une étiquette.

## Références

- [ADR-004](ADR-004-packaging-docker-railway.md), [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) (`SEC-01`)
- [`threat-model.md`](../security/threat-model.md) §4.3 (chaîne de fabrication)
- [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §6 (O3)
- Ticket #12
