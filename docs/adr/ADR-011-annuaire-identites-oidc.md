# ADR-011 — Annuaire des personnes : noms lisibles dans les règles, identité par (`iss`, `sub`)

**Statut :** acceptée, 10 décembre 2026 ; points 2, 4 et 5 remplacés par [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md).

## Contexte

Jusqu'ici, le nom d'une personne dans les règles venait de son email : `etienne@acme.test` devenait `etienne`. L'email n'est pas une clé d'identité sûre :

- il change (changement de nom, de domaine) et une adresse quittée peut être réattribuée à quelqu'un d'autre, qui hériterait alors des droits ;
- sans `ORG_DOMAIN`, `etienne@acme.test` et `etienne@gmail.com` donnent le même nom.

OpenID Connect garantit au contraire une revendication `sub` dans chaque jeton d'identité : unique chez l'émetteur et jamais réattribuée. La vraie clé est le couple (`iss`, `sub`) : le même compte a un autre `sub` chez un autre émetteur (instance Clerk de développement ou de production, Google…). Certains fournisseurs rendent même un `sub` différent par client OAuth (« identifiants par paire ») ; Clerk et Google non.

Mettre des `sub` bruts dans les `.permissions` (`"user_3NEw…": admin`) les rendrait illisibles et impossibles à relire dans une demande de fusion, et une faute de frappe y passerait inaperçue.

> **Update (ADR-012):** the directory is now required, in `version: 2`, and also names the super-admins (`admin: true`); `.org/admins.yaml` is gone. Points 2, 4 and 5 below are replaced.

## Décision

1. **Les règles gardent des noms lisibles** (`etienne`, `@dev`).
2. **Un annuaire facultatif, `.org/users.yaml`, relie chaque nom à son identité** :

   ```yaml
   version: 1
   users:
     etienne:
       iss: https://clerk.gitfacet.com     # facultatif : absent, tout émetteur de la passerelle
       sub: user_3NEw3KXA9sHcDcnpr3aBU6AQy2l
       email: etienne@acme.test            # sert seulement tant que sub est absent
   ```

3. **La passerelle retient le nom ainsi** (annuaire de la dernière tête vue) : (`iss`, `sub`) déclaré → ce nom ; sinon entrée sans `sub` dont l'email vaut l'email vérifié → ce nom, avec une ligne de journal donnant le `sub` à ajouter (liaison en attente) ; sinon le nom calculé par le fournisseur. Si ce nom calculé est déclaré pour une autre personne : **403**, jamais ses droits.
4. **Avec un annuaire, tout nom cité par les règles doit y figurer** (super-admins, groupes, `grants`), les `agent-…` exceptés. L'erreur est refusée au push : une faute de frappe ne crée jamais un nom libre que n'importe quel compte pourrait prendre.
5. **Sans annuaire, rien ne change** : le nom vient de l'email comme avant. Le fournisseur `dev` (banc E2E) n'a pas d'émetteur : son nom est pris tel quel.

## Conséquences

- La brique d'identité rend désormais `issuer` et l'email vérifié en plus de `person` et `external_subject`.
- Changer de fournisseur d'identité (Clerk de développement vers production, ou vers Google) revient à mettre à jour `iss` et `sub` dans l'annuaire ; les règles ne bougent pas.
- La première liaison se fait par l'email vérifié (entrée sans `sub`) ou à la main ; ensuite seul le `sub` compte. Le journal de la passerelle donne le `sub` à recopier.
- Le nom est lu une fois par requête, sur la dernière tête vue (ou lue chez josh si aucune ne l'est encore) : une modification de l'annuaire s'applique dès la requête suivante.
- Côté SaaS, l'appartenance aux espaces de travail utilise déjà le `sub` Clerk (`ClerkSaasResolver`) : l'annuaire aligne les règles des dépôts sur la même clé.

## Alternatives écartées

- **`sub` bruts dans les `.permissions`** : illisibles, impossibles à relire, faute de frappe silencieuse.
- **Email complet comme nom** : lisible mais réattribuable, et faux dès qu'une personne change d'adresse.
- **Liaison automatique écrite par la passerelle** : la passerelle n'écrit jamais dans le dépôt des règles ; la liaison reste une modification relue par un super-admin.

## Références

- OpenID Connect Core 1.0, §2 (revendication `sub`) et §8 (identifiants par paire)
- [`format-permissions`](../../openspec/specs/format-permissions/spec.md), [`identite`](../../openspec/specs/identite/spec.md)
- [ADR-001](ADR-001-modele-acl.md), [ADR-005](ADR-005-authentification-duale.md), [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) (O1 : format des identités en SaaS)
