## Context

Lot C (`Opus-Web`) de la Vague 2. Références : `docs/design/saas-multitenant-blueprint.md` §4 (le plan), `docs/design/opus-work-packages.md` §5, `docs/design/wave2-reconciliation.md`, `docs/security/remediation-plan.md` lot E et §7.

## Goals / Non-Goals

**Goals :** suivre le plan §4 tel qu'écrit ; logique dans `web/lib/` à dépendances injectées, testée sans réseau ; routes réduites au branchement.

**Non-Goals :** facturation, gestion des membres (elle reste dans Clerk), création réelle de la GitHub App et réglage de Clerk.

## Decisions

1. **Découpage.** `lib/` contient la logique pure (`repo-token`, `internal-api`, `github-app`, `github-state`, `github-install`, `github-sync`, `github-webhook`, `org`) ; `lib/server/` branche Clerk, Postgres et `fetch` (marqué `server-only`). Les tests utilisent un store en mémoire et un faux `fetch`.
2. **Coût constant de la route interne.** Clerk puis une seule requête SQL sont toujours appelés pour une demande bien formée ; dépôt inconnu, désactivé, installation suspendue et non-membre donnent le même 403.
3. **Jetons.** Cache en mémoire par `(installation_id, github_repo_id)`, ignoré à moins de 10 minutes de l'échéance, 50 minutes au plus, 1 000 entrées, demandes simultanées partagées. Le jeton de synchronisation (`metadata: read`, toute l'installation) n'est jamais gardé.
4. **Webhook.** Corps borné à 1 Mio (plan de remédiation §7.3, plus strict que les 5 Mio du plan). Il ne rattache jamais rien : il relit l'état par `syncInstallation`, marque supprimée ou suspendue.
5. **Explorateur des droits.** Dépôt, branche et jeton `contents: read` fournis par la page ; modèle mis en cache par commit ; aperçu des fichiers par une route serveur (`/api/org/repos/[id]/raw`) pour que les dépôts privés fonctionnent sans envoyer de jeton au navigateur.

## Écarts au plan

| Point du plan | Écart | Raison |
|---|---|---|
| §4.5 étape 1 : refuser une requête qui porte `X-Forwarded-For` | non fait | Next.js ajoute lui-même `X-Forwarded-For` à chaque requête (`base-server`), la vérification refuserait tout. Le plan prévoit ce retrait si V3 est faux ; le secret partagé reste le contrôle |
| §4.3.7 : corps du webhook ≤ 5 Mio | ≤ 1 Mio | exigence SEC-09 §7.3 du plan de remédiation, plus stricte |
| remédiation E6 : fichier `0002_constraints.sql` | contraintes placées dans `0002_github_installations.sql` | un seul fichier 0002, comme le demandent le plan et la réconciliation |
| §4.3.5 : cookie `gf_claim` | contient aussi les noms des comptes et l'identité GitHub de l'installateur (signés, aucun jeton) | la page de choix doit afficher les comptes, et la ligne d'installation garde qui l'a installée |

## Risks / Trade-offs

- La politique de contenu dépend de la clé publique Clerk fournie à la construction ; un domaine personnalisé non fourni à la construction bloquerait Clerk.
- Les points V1 à V3 du plan §6 restent à vérifier sur la vraie GitHub App de préproduction.
