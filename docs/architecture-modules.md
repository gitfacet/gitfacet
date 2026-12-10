# Architecture par modules

La passerelle git-acl se découpe en un **cœur** (droits, vue filtrée, relais Git) et **quatre modules injectables** (dépôt servi, identité, accès à l'amont, lecture des règles). Ce document décrit le découpage en place depuis la passe 2 (lot A, tickets #16, #17, #22, #23), les interfaces Rust, leur assemblage et l'historique de la migration. Décision : [ADR-003](adr/ADR-003-architecture-modulaire.md).

Termes : un **module injectable** est une implémentation interchangeable d'une interface (un *trait* Rust), choisie au démarrage. Le **locataire** (*tenant*) est le couple organisation + dépôt servi par une requête. L'**amont** est le dépôt Git complet (GitHub en production, dépôt local dans le banc). **josh-proxy** est le serveur qui calcule les vues filtrées d'un dépôt Git.

## 1. Vue d'ensemble

```text
client git ──HTTP──▶ passerelle (server/crates/gateway)
                       │  1. TenantResolver   : quel dépôt ?
                       │  2. IdentityProvider : qui ?
                       │  3. PolicyStore      : tête H et règles à H
                       │  4. acl (cœur pur)   : rôles → filtre josh
                       │  5. relais           : @H<filtre>.git
                       ▼
                     josh-proxy durci ──UpstreamBackend──▶ amont (GitHub / dépôt local)
```

## 1 bis. État en place (passe 2, lot A)

| Crate | Rôle |
|---|---|
| `server/crates/acl` | Cœur pur : `.permissions`, rôles, filtre josh, refus au push, classement des refus de l'amont (#23) |
| `server/crates/core` (`gitacl-core`) | Types et interfaces partagés, cache des règles `AclStore`, entretien des paquets de josh (`PackMaintenance`, #16), lancement sûr de `git` (`gitcmd`), masquage des secrets. Ne dépend d'aucun module, ni d'`axum`, ni de `jsonwebtoken` |
| `server/crates/gateway` | Bibliothèque `gitacl_gateway` (chaîne HTTP, relais, push, `StaticJosh`) et binaire `git-acl-gateway` (image OSS), seul endroit qui choisit les modules |
| `server/modules/tenant-single` | Un seul dépôt : `GITACL_REPO` (repli `GITHUB_REPO`), `GITACL_BRANCH` |
| `server/modules/identity-dev`, `identity-oidc` | Identité à deux champs : `person` (nom dans les droits) et `external_subject` (identifiant stable, `sub` en OIDC) ; `OIDC_USER_CLAIM` |
| `server/modules/upstream-github`, `upstream-local-git` | Accès à l'amont, choisi par `UPSTREAM_BACKEND` (`github` par défaut, `local-git` pour les bancs) |
| `server/modules/policy-josh` | `JoshPolicy` : tête par l'API GraphQL de josh, règles par la vue des droits |

Fonctionnalités Cargo du binaire (toutes actives par défaut) : `tenant-single`, `policy-josh`, `identity-dev`, `identity-oidc`, `upstream-github`, `upstream-local-git`. Une construction sans module d'identité ou sans module d'amont échoue à la compilation ; un module absent choisi par variable arrête le démarrage (« module absent de cette image »).

Ordre de la chaîne HTTP : routes fixes (`/healthz`, `/ready`, découverte), chemin du dépôt, identité (401), dépôt servi (404 indiscernable), bail josh et durcissement (503), droits, relais. L'identité est vérifiée **avant** la recherche du dépôt : un client anonyme reçoit 401 quel que soit le chemin, sans rien apprendre de l'existence du dépôt.

## 2. Composants du dépôt

| Dossier | Rôle | État |
|---|---|---|
| `cli/` | CLI `gfct` : `auth login` (découverte, PKCE, retour local), assistant d'identifiants de `git` | En place ; `logout`, `whoami` à faire |
| `server/crates/acl` | Cœur pur, sans entrée-sortie : lecture des `.permissions` et `.org/`, rôles, compilation du filtre josh, coupure dans le temps (`periods.rs`) | En place ; `@all` intégré et refus au push à faire |
| `server/crates/core` | Types, interfaces, cache des règles, entretien des paquets de josh | En place (passe 2) |
| `server/crates/gateway` | Bibliothèque `gitacl_gateway` et binaire `git-acl-gateway` : chaîne HTTP, relais Git, push contrôlé, `/ready`, découverte | En place |
| `server/modules/*` | Six modules injectables (§1 bis) | En place (passe 2) |
| `dist/` | Image Docker privée de production (passerelle + josh durci), cible Railway | En cours (hors de ce lot de documentation) |
| `tests/phase0/` | Preuves techniques sur josh seul | Fait |
| `tests/e2e/` | Banc de bout en bout hermétique, catalogue des 72 scénarios | Lecture en place ; catalogue à brancher |
| `tests/idp/` | Fournisseur d'identité simulé pour tester la chaîne OIDC | En place |
| `server/crates/acl/tests/fixtures/company-repo/` | Dépôt d'exemple, lu par les tests de `server/crates/acl` (ancien `examples/company-repo/`, déplacé en passe 2) | En place |
| `site/`, `web/` | Page statique de présentation ; interface web Next.js | En attente de la décision #11 ([ADR-006](adr/ADR-006-revue-pr1.md), point 6) |

## 3. Découpage de `gateway` avant la passe 2 (historique)

| Fichier | Contenu | Module visé |
|---|---|---|
| `config.rs` | `Config::from_env` : `GITACL_LISTEN`, `GITACL_JOSH_URL`, `GITACL_REPO`, `GITACL_BRANCH`, `GITACL_STATE_DIR`, jeton de service amont | `tenant-single` (dépôt) + `upstream-*` (jeton) |
| `identity.rs` | `enum Verdict`, `enum Provider { Dev, Oidc }`, contrôles du jeton, clés publiques | `identity-dev`, `identity-oidc` |
| `acl_store.rs` | `trait RulesSource`, `JoshSource` (GraphQL de josh, fetch de la vue des droits), cache `AclStore<S>` | `core` (trait, cache) + `policy-josh` |
| `proxy.rs` | `App<S>`, routage, relais vers josh, réécriture de l'annonce, contrôle du durcissement | reste dans `gateway` |
| `pktline.rs` | Lecture et écriture du protocole Git (lignes `pkt-line`) | reste dans `gateway` |
| `main.rs` | Assemblage | reste dans `gateway`, devient le seul endroit qui choisit les modules |

## 4. Interfaces visées (crate `server/crates/core`)

Même style que `RulesSource` aujourd'hui : méthodes qui rendent `impl Future + Send`, sans objets dynamiques ; assemblage par types génériques.

```rust
// --- Types partagés -------------------------------------------------------

/// Ce que la passerelle sait de la requête avant toute décision.
pub struct RequestTarget<'a> {
    pub host: &'a str,       // en-tête Host
    pub repo_path: &'a str,  // ex. "acme/company-brain" (sans ".git")
}

/// Le dépôt servi et son organisation.
#[derive(Clone)]
pub struct TenantContext {
    pub id: String,            // identifiant stable, utilisé dans les caches et le journal
    pub repo: String,          // chemin du dépôt chez josh (aujourd'hui GITACL_REPO)
    pub branch: String,        // "main"
    pub public_url: Option<String>,
}

pub enum TenantError {
    Unknown,      // → 404, sans dire si le dépôt existe ailleurs
    Unavailable,  // → 503
}

/// Réponse de la brique d'identité (déjà en place dans identity.rs).
pub enum Verdict {
    Person(String),       // identifiant conforme à ^[a-z0-9][a-z0-9._-]*$, sans "agent-"
    Refused(String),      // → 401 + WWW-Authenticate: Basic ; motif au journal seulement
    Unavailable(String),  // → 503 sans WWW-Authenticate
}

/// Document de découverte RFC 9728 (/.well-known/oauth-protected-resource).
pub struct ProtectedResourceMetadata {
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub gitfacet_cli_client_id: Option<String>,
    pub gitfacet_cli_client_secret: Option<String>,
}

/// Accès préparé à l'amont, opaque pour le cœur.
pub struct UpstreamAccess {
    pub repo: String,                   // chemin à demander à josh
    pub authorization: Option<String>,  // en-tête Authorization vers josh → amont
}

pub struct RightsLogEntry { pub filtered: String, pub original: String, pub parents: Vec<String> }

// --- Interfaces -----------------------------------------------------------

pub trait TenantResolver: Send + Sync {
    fn resolve(&self, target: &RequestTarget<'_>)
        -> impl Future<Output = Result<TenantContext, TenantError>> + Send;
}

pub trait IdentityProvider: Send + Sync {
    /// Nom écrit dans chaque ligne de journal ("dev", "oidc").
    fn name(&self) -> &'static str;
    /// Seule question posée : qui a fait cette requête ?
    fn identify(&self, tenant: &TenantContext, basic_user: &str, secret: &str)
        -> impl Future<Output = Verdict> + Send;
    /// Utilisé par /ready (clés publiques chargées, etc.).
    fn is_ready(&self) -> impl Future<Output = bool> + Send;
    /// None → 404 (cas de "dev").
    fn discovery(&self, tenant: &TenantContext) -> Option<ProtectedResourceMetadata>;
}

pub trait UpstreamBackend: Send + Sync {
    fn kind(&self) -> &'static str;  // "github", "local-git"
    fn access(&self, tenant: &TenantContext)
        -> impl Future<Output = anyhow::Result<UpstreamAccess>> + Send;
}

/// Généralisation de RulesSource : mêmes méthodes, plus le locataire.
pub trait PolicyStore: Send + Sync {
    fn head(&self, tenant: &TenantContext)
        -> impl Future<Output = anyhow::Result<String>> + Send;
    fn rules_files(&self, tenant: &TenantContext, head: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn rights_log(&self, tenant: &TenantContext, head: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<RightsLogEntry>>> + Send;
    fn rules_files_of(&self, tenant: &TenantContext, filtered: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn first_parent_history(&self, tenant: &TenantContext, from: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<(String, Vec<String>)>>> + Send;
}
```

## 5. Assemblage

```rust
pub struct Gateway<T, I, U, P> {
    pub tenants: T,
    pub identity: I,
    pub upstream: U,
    pub policy: AclStore<P>,  // cache par (locataire, commit) au-dessus de PolicyStore
    pub http: reqwest::Client,
}

impl<T: TenantResolver, I: IdentityProvider, U: UpstreamBackend, P: PolicyStore>
    Gateway<T, I, U, P>
{
    // handle(req) : resolve → identify → head + règles → acl::compile → relais
}
```

Quand deux implémentations doivent coexister dans un même binaire (par exemple `dev` et `oidc` choisis par `IDENTITY_PROVIDER`), elles sont réunies dans un `enum` qui implémente le trait, comme `enum Provider` aujourd'hui :

```rust
pub enum AnyIdentity { Dev(identity_dev::Dev), Oidc(identity_oidc::Oidc) }
impl IdentityProvider for AnyIdentity { /* délègue à la variante */ }
```

Assemblages prévus :

| Usage | Locataire | Identité | Amont | Règles |
|---|---|---|---|---|
| Banc E2E (`tests/e2e/`) | `tenant-single` | `identity-dev` | `upstream-local-git` | `policy-josh` |
| Railway (`dist/`) | `tenant-single` | `identity-oidc` | `upstream-github` | `policy-josh` |
| Tests unitaires du relais | `tenant-single` | faux | faux | faux `PolicyStore` |

Disposition visée :

```text
server/
  crates/
    acl/        cœur pur (inchangé)
    core/       nouveau : types et traits ci-dessus, AclStore (cache)
    gateway/    relais, pkt-line, routage, main.rs (assemblage)
  modules/
    identity-dev/        Basic username, sans vérification
    identity-oidc/       jeton OIDC, clés publiques, découverte RFC 9728
    upstream-github/     jeton de service GitHub
    upstream-local-git/  dépôt local du banc
    tenant-single/       un seul dépôt, depuis GITACL_REPO et GITACL_BRANCH
    policy-josh/         JoshSource : GraphQL de josh et vue des droits
```

## 6. Plan de migration (passe 2)

Étapes 1 à 6 et 8 faites (lot A) ; la copie v2 de la fixture pour les tests de compatibilité reste à faire. Plan d'origine :

À faire **après** ce lot de documentation, un pas par demande de fusion, sans changement de comportement ; le banc E2E et `cargo test` doivent rester verts à chaque pas.

1. **Créer `server/crates/core`** : y déplacer `Verdict`, `RightsLogEntry`, `Bounded`, `AclStore<S>` et le trait `RulesSource` renommé `PolicyStore` (paramètre `tenant` ajouté, ignoré au début).
2. **Identité** : couper `identity.rs` en `modules/identity-dev` et `modules/identity-oidc` ; garder `enum Provider` comme assemblage dans `gateway` ; déplacer la découverte RFC 9728 de `proxy.rs` vers `IdentityProvider::discovery`.
3. **Règles** : déplacer `JoshSource` dans `modules/policy-josh`.
4. **Locataire** : extraire de `Config` la partie dépôt (`GITACL_REPO`, `GITACL_BRANCH`, `PUBLIC_URL`) dans `modules/tenant-single` ; `Config` ne garde que l'écoute, josh et le dossier d'état.
5. **Amont** : extraire `upstream_auth` (`GITACL_UPSTREAM_TOKEN`, `GITACL_UPSTREAM_USER`) dans `modules/upstream-github` ; écrire `modules/upstream-local-git` pour le banc.
6. **Assemblage** : `main.rs` choisit les modules ; fonctionnalités Cargo pour exclure `identity-dev` de l'image de production si souhaité. Adapter `dist/Dockerfile` et `tests/e2e/passerelle.Dockerfile` en conséquence.
7. **Références aux anciens documents** : mettre à jour les commentaires de code (`server/`, `tests/`, `web/lib/acl.ts`) et `server/README.md` qui citent `docs/permissions-spec.md`, `docs/plan-passerelle-fetch.md`, `docs/protocol.md` ; puis supprimer les pages de renvoi de `docs/`.
8. **Fixture** : déplacer `examples/company-repo/` dans `server/crates/acl/tests/fixtures/` en mettant à jour `server/crates/acl/tests/compile.rs` dans le même commit ; l'aligner sur le format strict (sans `files:`), en gardant une copie v2 pour les tests de compatibilité en lecture.
9. **`site/` et `web/`** : trancher le ticket #11 ([ADR-006](adr/ADR-006-revue-pr1.md), point 6) avant d'y toucher.
