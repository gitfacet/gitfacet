# ADR-005 — Authentification : fournisseurs `dev` et `oidc`, connexion par la CLI `gfct`

**Statut :** acceptée, 9 décembre 2026. Remplace la « page de connexion web » et le fournisseur Google seul de la proposition `mvp-phase-1`.

## Contexte

`git` sait seulement envoyer un nom d'utilisateur et un mot de passe (HTTP Basic). La passerelle doit savoir qui fait la requête, sans garder d'état ni posséder de clé de signature. Il faut aussi un mode sans aucune dépendance extérieure pour le banc E2E et le développement local.

## Décision

1. **Une brique d'identité, deux fournisseurs**, choisis par `IDENTITY_PROVIDER` (défaut `oidc`) :
   - `oidc` : le mot de passe est un jeton d'identité signé par l'émetteur de l'entreprise (Clerk, Google ou autre). Contrôles : algorithme RS256, signature, émetteur, destinataire (`OIDC_AUDIENCES`), expiration, durée de vie d'au plus 1 h, email vérifié du domaine `ORG_DOMAIN`, organisation `OIDC_ORG_ID` si définie. L'identité est la partie de l'email avant `@`.
   - `dev` : l'identité est le nom d'utilisateur HTTP Basic, sans vérification. Réservé au banc E2E et au développement local.
2. **Trois réponses seulement** : personne, refus (401), indisponible (503, sans repli). `git` n'efface le jeton enregistré qu'après un 401.
3. **`dev` jamais implicite** : jamais par défaut ni par repli ; avec `dev`, toute variable `OIDC_*` ou `ORG_DOMAIN` arrête le démarrage ; avertissement au démarrage et nom du fournisseur dans chaque ligne de journal.
4. **Connexion par la CLI `gfct`**, à la manière de `gh auth login` : `gfct auth login --url <passerelle>` lit la découverte `/.well-known/oauth-protected-resource` (norme RFC 9728 : document public qui indique l'émetteur et le client OAuth de la CLI, champ `gitfacet_cli_client_id`), ouvre la connexion dans le navigateur avec PKCE S256 (protection contre le vol du code de connexion), retour sur `127.0.0.1`, puis configure `git` pour utiliser `gfct` comme assistant d'identifiants de cette seule adresse. Renouvellement automatique du jeton.
5. **Pas de page de connexion web** sur la passerelle ; la découverte répond 404 en `dev`.

## Conséquences

- Le reste de la passerelle ne voit qu'un identifiant ; changer de fournisseur ne change pas les droits.
- Un jeton reste valide jusqu'à son expiration (au plus 1 h) même après un départ : les droits, eux, sont recalculés à chaque requête.
- `logout` et `whoami` restent à écrire dans la CLI.
- Spécifications : [`identite`](../../openspec/specs/identite/spec.md), [`cli`](../../openspec/specs/cli/spec.md).

## Alternatives écartées

- **Page web qui affiche un jeton à copier** : manipulation manuelle, jeton exposé dans le presse-papiers.
- **Clés SSH ou jetons GitHub** : la passerelle devrait gérer un annuaire de clés, contraire à « aucun état ».
- **Jetons signés par la passerelle** : une clé de signature à protéger et à faire tourner.
- **Repli automatique sur `dev` si l'émetteur est injoignable** : n'importe qui deviendrait super-admin pendant une panne.
