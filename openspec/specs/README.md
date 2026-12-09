# Spécifications canoniques

Ces fichiers sont la **source de vérité** du comportement de git-acl (GitFacet). Ils ont été consolidés le 9 décembre 2026 à partir de la proposition [`openspec/changes/mvp-phase-1/`](../changes/mvp-phase-1/README.md), du catalogue E2E [`tests/e2e/SCENARIOS.md`](../../tests/e2e/SCENARIOS.md), du code de `server/` et `cli/`, et des décisions de [`docs/adr/`](../../docs/adr/README.md). En cas de désaccord avec un document de [`docs/archive/`](../../docs/archive/README.md), ce sont ces spécifications qui comptent.

Format : chaque capacité a un `spec.md` avec `## Purpose` (objet), puis des `### Requirement:` (exigences, avec les mots SHALL / MUST de la norme : « doit ») et des `#### Scenario:` (exemples GIVEN / WHEN / THEN : « étant donné / quand / alors »).

## Capacités

| Capacité | Objet | État dans le code |
|---|---|---|
| [`format-permissions`](format-permissions/spec.md) | Fichiers `.permissions` et `.org/` : syntaxe, rôles, groupes, `@all` intégré, granularité dossier | Lecture en place ; refus au push à construire avec le push |
| [`resolution-droits`](resolution-droits/spec.md) | Calcul du rôle effectif d'une identité sur chaque dossier | En place (`server/crates/acl`), sauf `@all` intégré |
| [`vue-filtree`](vue-filtree/spec.md) | Ce qu'une identité reçoit au clone et au fetch | En place (`server/crates/gateway`) |
| [`controle-push`](controle-push/spec.md) | Acceptation ou refus d'un push, format des refus | À construire : tout push répond 403 aujourd'hui |
| [`identite`](identite/spec.md) | Qui fait la requête : fournisseurs `dev` et `oidc`, découverte pour la CLI | En place |
| [`cli`](cli/spec.md) | `gfct auth login` et assistant d'identifiants de `git` | En place, sauf `logout` et `whoami` |
| [`image-deployable`](image-deployable/spec.md) | Image Docker, configuration, journal, déploiement Railway | Image du banc en place ; image privée `dist/` et Railway en cours |
| [`banc-e2e`](banc-e2e/spec.md) | Banc de bout en bout hermétique et ses 72 scénarios | Banc en place (lecture) ; catalogue à brancher |

## Décisions reflétées partout

1. Granularité dossier uniquement : la clé `files:` est refusée au push (code `format`), lue pour compatibilité ([ADR-001](../../docs/adr/ADR-001-modele-acl.md)).
2. `git rm -r` d'un dossier visible qui contient un sous-dossier caché : le contenu visible est supprimé, le sous-dossier caché est gardé tel quel (S07, [ADR-002](../../docs/adr/ADR-002-controle-push.md)).
3. `@all` intégré = toute personne authentifiée ; `.org/groups/all.yaml` refusé au push ; `.org/` modifiable par les seuls super-admins ([ADR-001](../../docs/adr/ADR-001-modele-acl.md)).
4. Agents (`agent-*`, `.org/agents.yaml`) hors périmètre.
5. Refus : `remote: git-acl: refusé : <chemin> : <code> : <explication>`, priorité `non-autorise` > `format` > `lecteurs-differents`, aucune fuite ([ADR-002](../../docs/adr/ADR-002-controle-push.md)).
6. Connexion par la CLI `gfct` et la découverte `/.well-known/oauth-protected-resource` ([ADR-005](../../docs/adr/ADR-005-authentification-duale.md)).
7. Banc E2E en `dev` devant un dépôt local, séparé du déploiement Railway en `oidc` avec une image privée ([ADR-004](../../docs/adr/ADR-004-packaging-docker-railway.md)).

## Changer une spécification

Une évolution passe par une nouvelle proposition dans `openspec/changes/<nom>/`, puis par la mise à jour de ces fichiers. Une décision structurante est d'abord écrite en ADR dans [`docs/adr/`](../../docs/adr/README.md).
