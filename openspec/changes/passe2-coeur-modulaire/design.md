## Context

Plan : `docs/design/saas-multitenant-blueprint.md` §2. Ce document ne reprend que les choix faits pendant la mise en œuvre et les écarts au plan.

## Decisions

1. **Origine de la découverte.** Le plan (§2.4) prévoyait une origine déduite de la requête quand `PUBLIC_URL` manque. Elle reste `PUBLIC_URL` seule (SEC-13 : jamais l'en-tête `Host`). Sans `PUBLIC_URL` alors que le fournisseur publie une découverte : `503` ; fournisseur sans découverte (`dev`) : `404`.
2. **Limites dans la configuration commune.** `GatewayConfig` porte un champ `limits` (débit, connexions, délais) en plus des champs du plan : les limites de SEC-05 restent réglables par variable comme avant.
3. **Refus de l'amont pendant la lecture des règles.** `RulesError` gagne la variante `UpstreamDenied(code)`, jamais gardée en cache. Elle donne `502` au client, la ligne `ALERTE configuration amont` au journal et un appel à `tenants.upstream_denied`. Un `401`/`403` de josh pendant un relais de lecture suit le même chemin.
4. **`upstream-local-git`.** Un jeton sans utilisateur est refusé au démarrage (josh ne saurait pas l'utiliser) ; un utilisateur seul est admis.
5. **Durcissement vérifié au premier bail.** Tant que la vérification de fond n'a pas abouti, le premier bail la fait lui-même avant tout relais ; un josh non durci donne `503`, puis l'arrêt du processus (code 2) comme avant.
6. **Écoute anonyme.** L'identification avant la résolution du dépôt fait répondre `401` (au lieu de `404`) à un client anonyme sur un dépôt qui n'est pas servi. Aucun scénario du banc de sécurité ne dépendait de l'ancien `404`.

## Risks / Trade-offs

- Le miroir de josh (`mirror`) n'est pas regroupé par la passerelle : la phase 0 n'a vérifié aucune commande pour lui. Le banc d'endurance relève son nombre de paquets pour information.
- En mode composé (josh dans un autre conteneur), aucun entretien automatique : `--gc` de josh seul, avertissement au démarrage.
