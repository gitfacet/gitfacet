# ADR-001 — Modèle de droits : granularité dossier, `@all` intégré, `.org/` réservé, pas d'agents

**Statut :** acceptée, 9 décembre 2026. Remplace les sections correspondantes de [`docs/archive/permissions-spec.md`](../archive/permissions-spec.md) (format v2).

## Contexte

Le format v2 historique (`files:`, `push_mode`, `history_on_grant`, `owners`, groupe `@all` défini par un fichier, comptes `agent-*`) a montré plusieurs failles à la revue de la PR #1 ([archive](../archive/decisions-a-trancher.md), points 1 à 4) :

1. Un `admin` de dossier pouvait supprimer un `.permissions` et rendre public un fichier caché.
2. Un `admin` de fichier seul ne voyait pas le `.permissions` qu'il devait modifier.
3. `push_mode: pr` était accepté mais ignoré : un admin croyait protéger un dossier sans que ce soit vrai.
4. `@all` défini par un fichier pouvait être vidé ou détourné.

Le dépôt de démonstration `etdej/git-acl-demo` utilise encore ce format v2.

## Décision

1. **Granularité dossier seule.** Un `.permissions` décrit un dossier ; pour cacher un fichier, on le range dans un sous-dossier en `inherit: false`. La clé `files:` est **refusée au push** avec le code `format` (scénario M12c).
2. **Clés retirées.** `push_mode`, `history_on_grant` et `owners` sont refusées au push avec le code `format`. L'historique montré après un octroi est toujours coupé à la date de l'octroi.
3. **Compatibilité en lecture.** La passerelle continue de **lire** un état v2 existant (dont `etdej/git-acl-demo`) sans le déclarer invalide. Seul un push qui ajoute ou modifie ces clés est refusé.
4. **`@all` intégré.** `@all` désigne toute personne authentifiée. Aucun fichier ne le définit ; `.org/groups/all.yaml` est refusé au push (scénario A15c).
5. **`.org/` réservé.** Seuls les super-admins (`.org/admins.yaml`) modifient `.org/`. `.org/` est lisible par qui lit la racine `/`, et n'est jamais servi seul : une vue sans aucun autre dossier répond 403.
6. **Dossier sans admin local accepté.** Un dossier en `inherit: false` peut n'avoir aucun `admin` local tant que `.org/admins.yaml` n'est pas vide : les super-admins l'administrent.
7. **Pas d'agents pour ce lot.** Le préfixe `agent-` est réservé ; `.org/agents.yaml` est refusé au push.

## Conséquences

- Le parseur de `server/crates/acl` doit distinguer « lire » (tolérant au v2) et « accepter au push » (strict). Aujourd'hui, il accepte encore `files:` et les clés retirées, et traite `@all` comme un groupe-fichier : ces points restent à faire avec le push.
- Le schéma de l'éditeur ([`docs/permissions.schema.json`](../permissions.schema.json)) décrit le format strict ; l'ancien est archivé ([`permissions-v2.schema.json`](../archive/permissions-v2.schema.json)).
- Spécifications : [`format-permissions`](../../openspec/specs/format-permissions/spec.md), [`resolution-droits`](../../openspec/specs/resolution-droits/spec.md).

## Alternatives écartées

- **Garder `files:` en corrigeant les règles** (option B du point 1) : diff sémantique du YAML, conflits Git et filtres josh plus coûteux, pour un besoin couvert par un sous-dossier.
- **Accepter `push_mode: pr` avec un avertissement** : la protection reste illusoire tant que les demandes de modification n'existent pas.
- **`@all` défini par un fichier** : un super-admin pouvait le vider par erreur et fermer tout le dépôt.
