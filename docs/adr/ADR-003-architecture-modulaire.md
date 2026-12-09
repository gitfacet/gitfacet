# ADR-003 — Architecture modulaire : cœur et modules injectables

**Statut :** acceptée, 9 décembre 2026. Mise en œuvre en passe 2 (déplacements de code décrits dans [`docs/architecture-modules.md`](../architecture-modules.md)) ; la passe 1 ne change que la documentation.

## Contexte

La passerelle (`server/crates/gateway`) mélange aujourd'hui quatre sujets dans le même binaire :

1. le choix du dépôt servi (`Config`, une seule instance = un seul dépôt) ;
2. l'identité (`identity.rs`, `enum Provider { Dev, Oidc }`) ;
3. l'accès à l'amont (jeton de service passé à josh) ;
4. la lecture des règles (`trait RulesSource`, implémentée par `JoshSource`).

Il faut pouvoir tester le cœur sans OIDC ni GitHub (banc E2E en `dev`, [ADR-004](ADR-004-packaging-docker-railway.md)), brancher plus tard plusieurs dépôts ou plusieurs organisations, et changer de fournisseur d'identité sans toucher aux droits.

## Décision

1. **Un cœur pur.** `server/crates/acl` reste sans entrée-sortie : il lit des fichiers de droits fournis, calcule les rôles et compile le filtre josh.
2. **Quatre interfaces injectables**, définies dans un nouveau crate `server/crates/core` :
   - `TenantResolver` : quel dépôt et quelle organisation pour cette requête ;
   - `IdentityProvider` : qui fait la requête (`Person`, `Refused`, `Unavailable`) ;
   - `UpstreamBackend` : comment joindre l'amont (GitHub, dépôt local) ;
   - `PolicyStore` : où lire la tête et les règles (généralisation de `RulesSource`).
3. **Style de Rust.** Même style que `RulesSource` aujourd'hui : méthodes qui rendent `impl Future + Send`, assemblage par types génériques (`Gateway<T, I, U, P>`) ou par `enum` quand plusieurs implémentations coexistent dans un même binaire ; pas d'objets dynamiques (`dyn`).
4. **Choix des modules au démarrage**, par variables d'environnement (`IDENTITY_PROVIDER`, etc.) et par options de compilation (fonctionnalités Cargo) pour ne pas embarquer un module inutile dans l'image.
5. **Le cœur ne voit jamais un jeton**, ni de l'utilisateur ni de l'amont : il reçoit une identité et un accès amont déjà préparés.

## Conséquences

- Le banc E2E assemble `tenant-single` + `identity-dev` + `upstream-local-git` + `policy-josh` ; Railway assemble `tenant-single` + `identity-oidc` + `upstream-github` + `policy-josh`.
- Les tests unitaires du relais utilisent déjà une fausse `RulesSource` ; ils passeront sur un faux `PolicyStore` sans réécriture de fond.
- Les déplacements de fichiers sont faits en passe 2, un module à la fois, sans changement de comportement, le banc E2E servant de filet.

## Alternatives écartées

- **Objets dynamiques (`Box<dyn …>`)** : impossibles directement avec des méthodes `async` sans boîte supplémentaire, et inutiles tant que le choix se fait au démarrage.
- **Un binaire par combinaison** : multiplie les images à publier et à tester.
- **Tout garder dans `gateway`** : chaque nouveau fournisseur ou nouvel amont toucherait le relais.
