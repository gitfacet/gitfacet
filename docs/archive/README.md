# Documents archivés

Ces documents ont été archivés le 9 décembre 2026. **Ils ne font plus foi** : ils sont gardés pour l'historique des décisions. La référence est dans [`openspec/specs/`](../../openspec/specs/README.md) (comportement), [`docs/adr/`](../adr/README.md) (décisions) et [`docs/architecture-modules.md`](../architecture-modules.md) (architecture).

| Document | Contenu d'origine | Remplacé par | Ce qui reste utile |
|---|---|---|---|
| [`architecture.md`](architecture.md) | Architecture « 4 modules » : `auth` OIDC seul, `WorkspaceResolver`, `JoshPool` multi-tenant, image publique | [`architecture-modules.md`](../architecture-modules.md), [ADR-003](../adr/ADR-003-architecture-modulaire.md), [ADR-004](../adr/ADR-004-packaging-docker-railway.md) | Modèle de visibilité et optimisation `birth_commit` |
| [`architecture-serveur.html`](architecture-serveur.html) | Schémas de cette même architecture | Idem | — |
| [`roadmap.md`](roadmap.md) | Feuille de route et résultats de la Phase 0 | [`docs/README.md`](../README.md) (état), [ADR-006](../adr/ADR-006-revue-pr1.md) | Mesures de la Phase 0 |
| [`decisions-a-trancher.md`](decisions-a-trancher.md) | Les 8 points de la revue de la PR #1 | [ADR-006](../adr/ADR-006-revue-pr1.md) | Constats détaillés de chaque point |
| [`permissions-spec.md`](permissions-spec.md) | Format v2 (`files:`, `push_mode`, `history_on_grant`, `owners`) | [`format-permissions`](../../openspec/specs/format-permissions/spec.md), [`resolution-droits`](../../openspec/specs/resolution-droits/spec.md), [ADR-001](../adr/ADR-001-modele-acl.md) | Sémantique de `files:`, encore lue pour `etdej/git-acl-demo` |
| [`permissions-v2.schema.json`](permissions-v2.schema.json) | Schéma JSON du format v2 | [`docs/permissions.schema.json`](../permissions.schema.json) (format strict) | — |
| [`protocol.md`](protocol.md) | Comportement de chaque commande Git, branches multiples | [`vue-filtree`](../../openspec/specs/vue-filtree/spec.md), [`controle-push`](../../openspec/specs/controle-push/spec.md) | Raisonnements sur `merge`, `rebase`, `worktree` |
| [`plan-passerelle-fetch.md`](plan-passerelle-fetch.md) | Plan de construction de la passerelle de lecture (étapes 0 à 6) | [`server/README.md`](../../server/README.md), [`architecture-modules.md`](../architecture-modules.md) | Choix techniques du relais (deux passes, adresse épinglée) |

Des pages de renvoi restent aux anciennes adresses `docs/permissions-spec.md`, `docs/protocol.md`, `docs/plan-passerelle-fetch.md` et `docs/decisions-a-trancher.md`, parce que du code et des tests les citent encore ; elles disparaîtront en passe 2.
