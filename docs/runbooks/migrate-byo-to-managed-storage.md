# Migrer les dépôts BYO vers GitFacet Storage

Cette migration remplace le stockage GitHub fourni par le client (`byo_github`) par un dépôt privé opaque dans un shard GitFacet Storage. La ligne de dépôt est mise à jour en place, donc les comptes de service et leurs secrets restent liés au même `repo_id`.

## Prérequis

- Node.js de la version déclarée par `web/package.json`.
- `DATABASE_URL` vers la base GitFacet.
- `GITHUB_APP_ID` et `GITHUB_APP_PRIVATE_KEY` pour lire les dépôts BYO.
- `GITHUB_STORAGE_APP_ID`, `GITHUB_STORAGE_APP_PRIVATE_KEY` et un shard via `GITHUB_STORAGE_POOL`, ou `GITHUB_STORAGE_ORG` avec `GITHUB_STORAGE_INSTALLATION_ID`.
- Les installations BYO concernées doivent être actives et accessibles par l’App.
- Pour purger le cache, configurer `GITACL_GATEWAY_INTERNAL_URL` et `INTERNAL_API_SECRET`.

## Prévisualiser

Depuis `web/`, la commande par défaut est sans écriture.

```sh
node scripts/migrate-byo-to-managed.mjs --dry-run
node scripts/migrate-byo-to-managed.mjs --dry-run --workspace acme --repo owner/name --json
```

Le résultat indique le slug public proposé, le shard choisi, le nombre de comptes de service et les conflits. Un slug existant ou réservé doit être corrigé avec `--repo-slug`. Cette option exige qu’un seul dépôt corresponde au filtre.

## Appliquer

```sh
node scripts/migrate-byo-to-managed.mjs --apply
node scripts/migrate-byo-to-managed.mjs --apply --workspace acme --repo-slug docs
```

Chaque dépôt est lu avant création, miroir et double vérification du SHA. Un mouvement de la branche est retenté. Toute erreur avant la bascule supprime au mieux le dépôt opaque nouvellement créé et ne modifie pas la base.

## Vérifier

Relancer la commande en `--dry-run`. Une migration terminée ne présente plus de candidat `byo_github`. Vérifier dans l’interface ou par API que le dépôt est privé, que l’état est `ready` et que le nombre de comptes de service est inchangé. La purge de passerelle est opportuniste et la base reste la source de vérité.

## URL de clone

Les clients passent de l’ancienne URL de réplica GitHub à l’URL du dépôt géré.

```text
/<workspace>/gh/<owner>/<repo>.git
→ /<workspace>/<repo_slug>.git
```

