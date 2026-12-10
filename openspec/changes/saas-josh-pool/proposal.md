## Why

Le SaaS GitFacet doit servir plusieurs organisations Clerk depuis une seule passerelle, sans qu'aucune organisation ne puisse lire le dépôt d'une autre ni en deviner l'existence. L'image OSS ne sert qu'un dépôt fixe, avec un seul josh-proxy lancé par `entrypoint.sh`. Le plan directeur (`docs/design/saas-multitenant-blueprint.md`, §3 et §5) et le lot B de `docs/design/opus-work-packages.md` (§4) fixent la cible : un résolveur de locataires adossé au plan de contrôle `web`, une réserve de josh-proxy (un par espace de travail actif) et une image dédiée.

## What Changes

- **Module `tenant-saas`** (`ClerkSaasResolver`, nom `saas`) : pour chaque demande, appelle `web` (`POST /api/internal/repo-token`, interface I4) pour savoir à quel espace de travail appartient le dépôt, si la personne en est membre et avec quel jeton GitHub le lire. Deux caches en mémoire vive (appartenances 60 s / 10 s, jetons 45 min au plus), un seul appel réseau pour des demandes simultanées, `"refresh": true` après un refus de l'amont. Aucun jeton sur disque ni au journal.
- **Module `josh-pool`** (`JoshPool`, nom `pool`) : un `josh-proxy` par espace de travail actif, au plus `JOSH_POOL_MAX_WORKERS`, chacun dans son propre groupe de processus et son propre dossier de cache ; arrêt sur inactivité (dossier conservé), reprise du plus anciennement utilisé, nettoyage du disque par seuils, entretien des paquets par `PackMaintenance`.
- **Binaire `gitfacet-saas`** : assemble `ClerkSaasResolver`, `Oidc` (multi-organisations, `OIDC_ORG_ID` refusé), `JoshPolicy` et `JoshPool`. `identity-dev` seulement par fonctionnalité Cargo, pour le banc.
- **Image `dist/Dockerfile.saas`** et **`dist/saas/`** : démarrage en root pour préparer le volume `/cache/josh`, abandon des droits par `su-exec`, `tini` en processus n° 1 en UID 2001 ; modèle Railway (`gateway` + `web` + Postgres).
- **Bancs** : `tests/e2e/run-multitenant-e2e.sh` (hermétique, scénarios M01 à M12) et `tests/e2e/run-saas-live-smoke.sh` (instance déployée, `SKIP` sans variables).

## Capabilities

### New Capabilities

- `pool-josh` : réserve de josh-proxy par espace de travail (plan §3.2).
- `locataires-saas` : résolution des dépôts par le plan de contrôle, caches, isolation et réponses (plan §3.1, §3.3, table du §2.4).

### Modified Capabilities

- `image-deployable` : « Aucun état durable » et « Processus non privilégié » restent vraies pour l'image OSS ; l'image SaaS a un volume de cache et démarre en root le temps de le préparer.

## Impact

- Code : `server/modules/tenant-saas`, `server/modules/josh-pool`, `server/crates/saas` ; aucun changement dans `gitacl-core`, la passerelle, les modules OSS, `Cargo.toml` ou `Cargo.lock`.
- Image : nouvelle image `gitfacet-saas` ; l'image OSS est inchangée.
- Exploitation : nouvelles variables (`GITFACET_*`, `INTERNAL_API_SECRET`, `JOSH_POOL_*`), un volume Railway sur `/cache/josh`, service `gateway` à une seule instance.
- Intégration continue : la tâche `e2e-multitenant` lance `bash tests/e2e/run-multitenant-e2e.sh`.
