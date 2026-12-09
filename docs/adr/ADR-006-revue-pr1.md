# ADR-006 — Suite de la revue de la PR #1 : les 8 points de « décisions à trancher »

**Statut :** acceptée, 9 décembre 2026 ; points 5 et 6 encore ouverts. Clôt [`docs/archive/decisions-a-trancher.md`](../archive/decisions-a-trancher.md).

## Contexte

La revue de la PR #1 (`d4a3976`) avait listé 8 décisions à prendre avant l'implémentation. Cette fiche donne, pour chacune, ce qui a été décidé et où c'est écrit.

## Décision, point par point

| N° | Sujet | Décision | Où |
|---|---|---|---|
| 1 | Garder `files:` dès le MVP | **Option A** : granularité dossier seule ; `files:` refusé au push (code `format`), lu pour compatibilité | [ADR-001](ADR-001-modele-acl.md), [`format-permissions`](../../openspec/specs/format-permissions/spec.md) |
| 2 | `push_mode: pr` en Phase 1 | **Refusé** au push (code `format`), plus jamais ignoré en silence | [ADR-001](ADR-001-modele-acl.md) |
| 3 | `inherit: false` et `history_on_grant` | **`history_on_grant` retiré** : l'historique est toujours coupé à la date de l'octroi ; la clé est refusée au push | [ADR-001](ADR-001-modele-acl.md), [`vue-filtree`](../../openspec/specs/vue-filtree/spec.md) |
| 4 | Dossier « super-admins seulement » | **Option A** : un dossier en `inherit: false` sans admin local est accepté tant que `.org/admins.yaml` n'est pas vide (exemple `juridique/`) | [ADR-001](ADR-001-modele-acl.md), [`format-permissions`](../../openspec/specs/format-permissions/spec.md) |
| 5 | Format des identités (identifiant ou email) | **Ouvert.** En attendant : identifiant mono-domaine `^[a-z0-9][a-z0-9._-]*$`, partie de l'email avant `@` du domaine `ORG_DOMAIN`. Les externes et le multi-domaine demanderont une nouvelle version du format | [ADR-005](ADR-005-authentification-duale.md), [`identite`](../../openspec/specs/identite/spec.md) |
| 6 | Interface web : un conteneur ou deux services | **Ouvert**, suivi dans le ticket #11. Aucune interface web n'est dans le MVP ; la connexion passe par la CLI `gfct` | [ADR-005](ADR-005-authentification-duale.md) |
| 7 | Doublons d'exemples et de sites | **Reporté en passe 2** : `brain/` n'existe plus ; `examples/company-repo/` reste la fixture lue par les tests de `server/crates/acl` ; le sort de `site/` et `web/` dépend du point 6 | [`architecture-modules.md`](../architecture-modules.md) |
| 8 | Preuve technique Phase 0 | **Fait** : banc `tests/phase0/` (rejeu du push à travers `:rev`, volume d'un fetch après retrait) ; banc `tests/e2e/` sur la vraie passerelle | [`tests/phase0/`](../../tests/phase0/README.md), [`tests/e2e/`](../../tests/e2e/README.md) |

## Conséquences

- `docs/decisions-a-trancher.md` devient une page de renvoi vers `docs/adr/`.
- Les points 5 et 6 gardent leur ligne dans « Questions encore ouvertes » de [`docs/adr/README.md`](README.md) jusqu'à leur propre fiche.
