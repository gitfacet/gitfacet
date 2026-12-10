# Décisions d'architecture (ADR)

Un ADR (*Architecture Decision Record*, fiche de décision d'architecture) note une décision structurante : le contexte, ce qui a été décidé, ce que ça change et ce qui a été écarté. Une fiche acceptée n'est plus réécrite ; si la décision change, une nouvelle fiche la remplace et l'ancienne passe au statut « remplacée ».

Les comportements détaillés sont dans les spécifications canoniques [`openspec/specs/`](../../openspec/specs/README.md) ; les fiches expliquent pourquoi.

## Fiches

| N° | Titre | Statut | Date |
|---|---|---|---|
| [ADR-001](ADR-001-modele-acl.md) | Modèle de droits : granularité dossier, `@all` intégré, `.org/` réservé, pas d'agents | Acceptée | 9 décembre 2026 |
| [ADR-002](ADR-002-controle-push.md) | Contrôle du push : refus sans fuite, priorité des codes, sous-dossier caché préservé | Acceptée | 9 décembre 2026 |
| [ADR-003](ADR-003-architecture-modulaire.md) | Architecture modulaire : cœur et modules injectables | Acceptée (mise en œuvre en passe 2) | 9 décembre 2026 |
| [ADR-004](ADR-004-packaging-docker-railway.md) | Image Docker privée, déploiement Railway, banc E2E séparé | Acceptée | 9 décembre 2026 |
| [ADR-005](ADR-005-authentification-duale.md) | Authentification : fournisseurs `dev` et `oidc`, connexion par la CLI `gfct` | Acceptée | 9 décembre 2026 |
| [ADR-006](ADR-006-revue-pr1.md) | Suite de la revue de la PR #1 : les 8 points de « décisions à trancher » | Acceptée (2 points ouverts) | 9 décembre 2026 |
| [ADR-007](ADR-007-pipeline-multi-locataire.md) | Chaîne de traitement multi-locataire : identité avant dépôt, bail josh, entretien par espace de travail | Acceptée | 10 décembre 2026 |

## Questions encore ouvertes

1. Identités externes ou multi-domaines (ADR-006, point 5) : le format actuel reste « identifiant mono-domaine ».
2. Interface web (`web/`) : un seul conteneur ou deux services (ADR-006, point 6), suivi dans le ticket #11.

## Écrire une fiche

Nom `ADR-<NNN>-<sujet>.md`, numéro suivant. Sections : Statut, Contexte, Décision, Conséquences, Alternatives écartées, Références. Ajouter la ligne au tableau ci-dessus et mettre à jour les spécifications concernées dans le même commit.
