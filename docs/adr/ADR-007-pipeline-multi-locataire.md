# ADR-007 — Chaîne de traitement multi-locataire

**Statut :** acceptée, 10 décembre 2026. Mise en œuvre par le lot A de la passe 2 (image OSS) ; le lot B y branche `tenant-saas` et `JoshPool` sans changer la chaîne.

## Contexte

[ADR-003](ADR-003-architecture-modulaire.md) a fixé un cœur et des modules injectables. Pour servir plusieurs organisations depuis une même passerelle (SaaS GitFacet), il faut aussi fixer **l'ordre** des décisions d'une requête, et ce que la passerelle révèle à chaque étape : un client ne doit jamais apprendre qu'un dépôt existe s'il n'y a pas droit. Il faut aussi que plusieurs josh-proxy (un par espace de travail) puissent être entretenus sans se gêner. Plan détaillé : `docs/design/saas-multitenant-blueprint.md`, §2.4 et §2.7.

## Décision

1. **Ordre fixe** pour toute requête Git :
   1. routes fixes (`/healthz`, `/ready`, découverte de la CLI) ;
   2. chemin du dépôt, validé sans aucun appel extérieur (`404` s'il est mal formé) ;
   3. identité (`IdentityProvider`) : `401` identique quel que soit le chemin, ou `503` sans `WWW-Authenticate` ;
   4. dépôt servi (`TenantResolver`) : `404` « dépôt introuvable ou accès refusé », le même pour un dépôt inexistant et un dépôt d'une autre organisation ; `503` si le résolveur est en panne ;
   5. bail sur josh (`JoshRuntime`) : `503` avec `Retry-After: 5` si l'entretien est en cours au-delà du seuil dur, `503` si josh n'est pas durci ;
   6. droits (`PolicyStore` puis `acl`) et relais.
2. **L'identité avant le dépôt.** Un client anonyme reçoit `401` sans que le dépôt soit recherché : le coût et la réponse ne dépendent pas de l'existence du dépôt.
3. **Bail josh.** Chaque requête prend un bail auprès de `JoshRuntime` (`StaticJosh` pour l'image OSS, `JoshPool` en SaaS). Le bail porte l'adresse de josh, l'état de son durcissement et, s'il est entretenu, une garde de `PackMaintenance`.
4. **Entretien par espace de travail.** `PackMaintenance` tient un verrou lecteurs/écrivain par espace de travail : les pushs le prennent en partage, le regroupement en exclusif ; les lectures ne l'attendent qu'au-delà du seuil dur. Le regroupement d'un espace ne retarde jamais un autre.
5. **Refus de l'amont remontés au résolveur.** Un `401`/`403` de l'amont, en lecture comme en écriture, appelle `tenants.upstream_denied(&tenant)` : en SaaS, le jeton en cache est oublié ; dans l'image OSS, une ligne de journal suffit.
6. **Assemblage générique.** `gitacl_gateway::Gateway<T, I, P, J>` et `serve` sont génériques ; chaque binaire (`git-acl-gateway`, futur `gitfacet-saas`) choisit ses modules. Aucun objet dynamique.

## Conséquences

- Un client anonyme reçoit désormais `401` (et non `404`) sur un dépôt que la passerelle ne sert pas.
- La boucle de regroupement shell de `dist/entrypoint.sh` disparaît : la passerelle entretient josh, et `/ready` répond `503` au seuil dur.
- `gitacl-core` ne dépend d'aucun module, ni d'`axum`, ni de `jsonwebtoken` ; le binaire OSS n'embarque ni `tenant-saas` ni `josh-pool` (vérifié en CI par `cargo tree`).

## Alternatives écartées

- **Résoudre le dépôt avant l'identité** : un client anonyme distinguerait un dépôt servi (`401`) d'un dépôt inconnu (`404`).
- **Objets dynamiques (`dyn Trait`)** pour les modules : écartés comme dans ADR-003 ; les enums de délégation de `main.rs` couvrent le choix au démarrage.
- **Regroupement par un processus à part** (boucle shell) : ne sait pas exclure les pushs en cours, et ne s'étend pas à plusieurs josh.

## Références

- [ADR-003](ADR-003-architecture-modulaire.md), [`docs/architecture-modules.md`](../architecture-modules.md)
- Écarts de spécification : `openspec/changes/passe2-coeur-modulaire/`
- Tickets #15, #16, #22, #23
