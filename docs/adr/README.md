# Décisions d'architecture (ADR)

Un ADR (*Architecture Decision Record*, fiche de décision d'architecture) note une décision structurante : le contexte, ce qui a été décidé, ce que ça change et ce qui a été écarté. Une fiche acceptée n'est plus réécrite ; si la décision change, une nouvelle fiche la remplace et l'ancienne passe au statut « remplacée ».

Les comportements détaillés sont dans les spécifications canoniques [`openspec/specs/`](../../openspec/specs/README.md) ; les fiches expliquent pourquoi.

## Fiches

| N° | Titre | Statut | Date |
|---|---|---|---|
| [ADR-001](ADR-001-modele-acl.md) | Modèle de droits : granularité dossier, `@all` intégré, `.org/` réservé, pas d'agents | Acceptée | 9 décembre 2026 |
| [ADR-002](ADR-002-controle-push.md) | Contrôle du push : refus sans fuite, priorité des codes, sous-dossier caché préservé | Acceptée | 9 décembre 2026 |
| [ADR-003](ADR-003-architecture-modulaire.md) | Architecture modulaire : cœur et modules injectables | Acceptée (mise en œuvre en passe 2) | 9 décembre 2026 |
| [ADR-004](ADR-004-packaging-docker-railway.md) | Image Docker privée, déploiement Railway, banc E2E séparé | Acceptée (point 2 remplacé par ADR-010 pour l'image open source) | 9 décembre 2026 |
| [ADR-005](ADR-005-authentification-duale.md) | Authentification : fournisseurs `dev` et `oidc`, connexion par la CLI `gfct` | Acceptée | 9 décembre 2026 |
| [ADR-006](ADR-006-revue-pr1.md) | Suite de la revue de la PR #1 : les 8 points de « décisions à trancher » | Acceptée (point 5 ouvert ; point 6 tranché par ADR-008) | 9 décembre 2026 |
| [ADR-007](ADR-007-pipeline-multi-locataire.md) | Chaîne de traitement multi-locataire : identité avant dépôt, bail josh, entretien par espace de travail | Acceptée | 10 décembre 2026 |
| [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md) | Infrastructure déclarative : OpenTofu, Railway, DNS GoDaddy et Clerk | Acceptée | 10 décembre 2026 |
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | Sécurité : durcissement issu de l'audit et pool de josh du SaaS | Acceptée (arbitrages restants : #26) | 10 décembre 2026 |
| [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md) | Publication open source dans `gitfacet/gitfacet-server`, protégée contre les demandes de fusion piégées | Acceptée (implémentation prévue) | 10 décembre 2026 |
| [ADR-011](ADR-011-annuaire-identites-oidc.md) | Annuaire des personnes : noms lisibles dans les règles, identité par (`iss`, `sub`) | Acceptée (points 2, 4, 5 remplacés par ADR-012) | 10 décembre 2026 |
| [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md) | Required directory `.org/users.yaml`, which also names the super-admins (`admins.yaml` removed) | Accepted | December 10, 2026 |

## Questions encore ouvertes

État au 10 décembre 2026. Le détail, avec le choix par défaut retenu pour chaque point, est dans [`revue-decisions.md`](revue-decisions.md).

1. **Domaine racine `gitfacet.com` (issue #25).** GoDaddy refuse un CNAME sur la racine : confier la zone DNS à Cloudflare, ou servir le site sur `www.gitfacet.com` ([ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md)). Bloque la production du site seulement.
2. **Arbitrages après l'audit de sécurité (issue #26)** : format des identités en SaaS (`SEC-02`, O1), protection cible de la route interne (`SEC-07`), lien entre auteur des commits et identité (`SEC-26`), qui peut connecter des dépôts (O2), image minimale (`SEC-18`) ([ADR-009](ADR-009-securite-durcissement-et-saas-pool.md)). Les choix par défaut sûrs sont en place.
3. **Activation de la production (issue #27)** : instance Clerk de production, jeton `GHCR_PULL_TOKEN`, création de la GitHub App (préproduction puis production), `SAAS_CD_ENABLED=true` et protection de l'environnement `production`, suppression de l'ancien projet `gitfacet-demo`.
4. **Choix par défaut du plan SaaS à confirmer (O1 à O5)** : format des identités en SaaS (O1, qui reprend le point 5 d'ADR-006), qui peut connecter des dépôts (O2), modules SaaS dans `dist/release/` (O3), isolation des ports de josh (O4), effacement du cache après désinstallation (O5).
5. **Faits à vérifier sur la vraie GitHub App et Railway (V1 à V5)** : V4 est vérifié (outil `su-exec` installé) ; V3 est tranché (vérification d'en-tête retirée, le secret partagé reste le contrôle) ; V1, V2 et V5 restent à constater en préproduction.

Le point 6 d'ADR-006 (interface web : un conteneur ou deux services) est tranché : deux services Railway, `gateway` et `web` ([ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md)).

## Écrire une fiche

Nom `ADR-<NNN>-<sujet>.md`, numéro suivant. Sections : Statut, Contexte, Décision, Conséquences, Alternatives écartées, Références. Ajouter la ligne au tableau ci-dessus et mettre à jour les spécifications concernées dans le même commit.
