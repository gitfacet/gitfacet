# Plan directeur : cœur modulaire, multi-locataire et plateforme SaaS GitFacet

**Statut :** conception validée pour la vague 2, 9 décembre 2026. Ce document ne change aucun code. Il fige les interfaces que les trois lots de [`opus-work-packages.md`](opus-work-packages.md) mettent en œuvre.

**Issues couvertes :** #15 (pool de josh et résolution du locataire), #16 (entretien des fichiers de paquet), #17 (catalogue de scénarios), #22 (découpage en modules), #23 (refus de l'amont). L'issue #13 (déploiement continu du SaaS) n'est couverte que pour la topologie Railway (§3.6).

**Il révise** [`docs/architecture-modules.md`](../architecture-modules.md) et [ADR-003](../adr/ADR-003-architecture-modulaire.md) sur quatre points, listés au §1.

## 0. Vocabulaire

| Terme | Sens |
|---|---|
| Passerelle | Le serveur Rust qui reçoit `git clone` / `git push`, applique les droits et relaie vers josh |
| josh | `josh-proxy`, le serveur qui calcule une vue filtrée d'un dépôt Git et la sert |
| Amont | Le dépôt Git complet (GitHub en production, serveur local dans les bancs) |
| Locataire | Le couple « espace de travail + dépôt » servi par une requête |
| Espace de travail (`workspace`) | Une organisation Clerk cliente. Identifiant : `default` en mono-locataire, un UUID en SaaS |
| Plan de contrôle | L'application web `web/` : base Postgres, GitHub App, interface |
| Fournisseur d'identité | Le service qui prouve qui est l'utilisateur (Clerk, via le protocole OIDC) |
| Jeton d'identité | Le jeton signé émis par le fournisseur d'identité, que `gfct` passe à `git` comme mot de passe |
| Jeton d'installation | Jeton GitHub d'une heure, limité à un dépôt, que la GitHub App obtient pour écrire dans l'amont |
| Fichier de paquet | Fichier `.pack` de Git. Le dépôt interne de josh en gagne un par clone et deux par push, et casse au-delà de 32 |
| Regroupement | `git repack` : fusionner les fichiers de paquet |
| Image OSS | Image Docker mono-locataire (`dist/Dockerfile`), binaire `git-acl-gateway` |
| Image SaaS | Image Docker multi-locataire (`dist/Dockerfile.saas`), binaire `gitfacet-saas` |

## 1. Décisions structurantes

| N° | Décision | Raison |
|---|---|---|
| D1 | **L'identité passe avant le locataire.** Ordre : validation du chemin → identité → locataire → josh → droits. `IdentityProvider::identify` ne reçoit plus le locataire. | `POST /api/internal/repo-token` exige l'identifiant Clerk de l'utilisateur. Une requête sans jeton valide ne doit rien apprendre sur l'existence d'un dépôt. |
| D2 | **`TenantResolver::resolve(target, identity)` rend le locataire et l'accès amont ensemble** (`Resolution`). `UpstreamBackend` n'est plus un paramètre du cœur : il est composé à l'intérieur de `tenant-single`. | En SaaS, le locataire et le jeton viennent du même appel HTTP. Deux interfaces séparées obligeraient à partager un cache caché entre elles. |
| D3 | **Nouvelle interface `JoshRuntime`** : « donne-moi un josh prêt pour ce locataire ». Deux implémentations : `StaticJosh` (un josh fixe, image OSS et bancs) et `JoshPool` (un josh par espace de travail, image SaaS). | Le cœur ne doit pas savoir si josh est unique ou multiple. |
| D4 | **`PolicyStore` reçoit une session de dépôt** (`RepoSession` : locataire + accès amont + josh) et gagne `exact_renames_at` et `all_paths_at`, oubliés dans `architecture-modules.md`. | Sans session, `JoshSource` ne peut pas savoir quel josh ni quel jeton utiliser. |
| D5 | **Deux binaires, un seul cœur.** `git-acl-gateway` (OSS) et `gitfacet-saas` (SaaS) appellent la même fonction `gitacl_gateway::serve`. Les fonctionnalités Cargo retirent les modules inutiles de chaque image. | Aucun `#[cfg]` dans le relais. Le lot B possède son propre fichier d'assemblage. |
| D6 | **Le SaaS a deux services Railway** (`gateway` et `web`) plus Postgres. La passerelle n'accède ni à Postgres ni à la clé privée de la GitHub App : elle demande un jeton à `web` par le réseau privé. | Écart assumé avec #13 (« un seul service »). La clé la plus sensible reste dans un seul service. |
| D7 | **L'adresse publique est le nom GitHub** : `https://git.gitfacet.com/<owner>/<repo>.git`. La clé de recherche est `workspace_repos.github_repo` (unique, en minuscules). `workspaces.slug` ne sert plus dans les adresses. | Contexte validé. Le commentaire de `0001_workspaces.sql` sur le `slug` est caduc. |
| D8 | **Réponse `404` unique** pour « dépôt inconnu », « dépôt d'une autre organisation » et « dépôt désactivé », après authentification. | Même comportement que GitHub pour un dépôt privé. `git` affiche « repository not found ». |
| D9 | **L'image OSS garde en vague 2 son josh unique lancé par `entrypoint.sh`**. La passerelle l'entretient par `GITACL_JOSH_DIR`. `JoshPool` (défaut `JOSH_POOL_MAX_WORKERS=1`) équipe l'image SaaS. La bascule de l'image OSS sur `JoshPool` est une étape d'intégration après fusion des lots A et B (§3.7). | Les lots A et B restent indépendants : aucun fichier partagé, aucun test de A ne dépend du code de B. |
| D10 | **Lier une installation GitHub exige deux preuves** : l'utilisateur est administrateur de l'organisation Clerk, et il est propriétaire du compte GitHub (compte personnel) ou administrateur de l'organisation GitHub. | Sans la seconde preuve, un simple administrateur d'un dépôt pourrait capter les dépôts ajoutés plus tard à l'installation (§4.3.4). |
| D11 | **Le refus de l'amont garde le code client `amont`** mais prend quatre explications fixes selon la cause. La cause exacte va au journal. | #23, sans casser les scénarios R5, C12, X15 qui cherchent `refusé : refs/heads/main : amont`. |
| D12 | **Les migrations SQL tournent au démarrage du conteneur `web`**, sous verrou Postgres, et restent lançables à la main. | Aucune dépendance à une fonction propre à Railway. |

Révisions d'ADR-003 : D1, D2, D3, D4. Le lot A les consigne dans une nouvelle `docs/adr/ADR-007-pipeline-multi-locataire.md`.

---

## 2. Partie 1 — Cœur : durcissement et découpage (#16, #17, #22, #23)

### 2.1 Espace de travail Cargo

```text
server/
  Cargo.toml                    members = ["crates/*", "modules/*"]
  Cargo.lock
  crates/
    acl/                        paquet `acl`               (inchangé, plus le classement du §2.8)
    core/                       paquet `gitacl-core`       (bibliothèque `gitacl_core`)
    gateway/                    paquet `git-acl-gateway`   (bibliothèque `gitacl_gateway` + binaire `git-acl-gateway`)
    saas/                       paquet `gitfacet-saas`     (binaire `gitfacet-saas`)            ← lot B
  modules/
    identity-dev/               paquet `gitacl-identity-dev`
    identity-oidc/              paquet `gitacl-identity-oidc`
    tenant-single/              paquet `gitacl-tenant-single`
    upstream-github/            paquet `gitacl-upstream-github`
    upstream-local-git/         paquet `gitacl-upstream-local-git`
    policy-josh/                paquet `gitacl-policy-josh`
    tenant-saas/                paquet `gitacl-tenant-saas`                                     ← lot B
    josh-pool/                  paquet `gitacl-josh-pool`                                       ← lot B
```

Le paquet du cœur ne peut pas s'appeler `core` : ce nom est celui de la bibliothèque de base de Rust.

**Règles de dépendance** (vérifiées par `cargo tree`, voir les critères du lot A) :

| Paquet | Dépend de | Ne dépend jamais de |
|---|---|---|
| `acl` | rien du dépôt | tout le reste |
| `gitacl-core` | `acl` | tout module, `axum`, `jsonwebtoken` |
| chaque module | `gitacl-core` (et `acl` si besoin) | un autre module, `git-acl-gateway` |
| `git-acl-gateway` (bibliothèque) | `gitacl-core`, `acl` | tout module |
| `git-acl-gateway` (binaire) | la bibliothèque + modules OSS | `gitacl-tenant-saas`, `gitacl-josh-pool` |
| `gitfacet-saas` | bibliothèque `gitacl_gateway`, `gitacl-identity-oidc`, `gitacl-policy-josh`, `gitacl-tenant-saas`, `gitacl-josh-pool` | `gitacl-tenant-single`, `gitacl-upstream-*` |

Seule exception à « un module ne dépend pas d'un autre » : aucune. `tenant-single` reçoit son `UpstreamBackend` en paramètre générique.

**Fonctionnalités Cargo de `git-acl-gateway`** (`server/crates/gateway/Cargo.toml`) :

```toml
[features]
default = ["tenant-single", "policy-josh", "identity-dev", "identity-oidc",
           "upstream-github", "upstream-local-git"]
tenant-single      = ["dep:gitacl-tenant-single"]
policy-josh        = ["dep:gitacl-policy-josh"]
identity-dev       = ["dep:gitacl-identity-dev"]
identity-oidc      = ["dep:gitacl-identity-oidc"]
upstream-github    = ["dep:gitacl-upstream-github"]
upstream-local-git = ["dep:gitacl-upstream-local-git"]

[[bin]]
name = "git-acl-gateway"
path = "src/main.rs"
required-features = ["tenant-single", "policy-josh"]
```

- `main.rs` porte `compile_error!` si aucune fonctionnalité `identity-*` ou aucune `upstream-*` n'est active.
- Image OSS de production possible sans le module de test : `--no-default-features --features tenant-single,policy-josh,identity-oidc,upstream-github`. `dist/Dockerfile` garde les fonctionnalités par défaut en vague 2 (les contrôles de `tests/ci/verify-dist-and-workflows.sh` lancent l'image en `IDENTITY_PROVIDER=dev`).
- Demander au démarrage un module absent du binaire arrête le processus avec `module absent de cette image : <nom>`.

**Fonctionnalités Cargo de `gitfacet-saas`** (`server/crates/saas/Cargo.toml`) :

```toml
[dependencies]
git-acl-gateway = { path = "../gateway", default-features = false }   # bibliothèque seule
gitacl-core = { path = "../core" }
gitacl-identity-oidc = { path = "../../modules/identity-oidc" }
gitacl-policy-josh   = { path = "../../modules/policy-josh" }
gitacl-tenant-saas   = { path = "../../modules/tenant-saas" }
gitacl-josh-pool     = { path = "../../modules/josh-pool" }
gitacl-identity-dev  = { path = "../../modules/identity-dev", optional = true }

[features]
default = []
identity-dev = ["dep:gitacl-identity-dev"]   # banc hermétique seulement, jamais en production
```

**Commandes de construction :**

| Image | Commande |
|---|---|
| OSS | `cargo build --release --locked -p git-acl-gateway` |
| SaaS | `cargo build --release --locked -p gitfacet-saas` |
| SaaS de banc | `cargo build --release --locked -p gitfacet-saas --features identity-dev` |

### 2.2 Types et interfaces de `gitacl-core`

Style inchangé : méthodes qui rendent `impl Future + Send`, pas d'objet dynamique pour les interfaces, assemblage par types génériques.

```rust
use std::{future::Future, path::Path, sync::{atomic::AtomicU8, Arc}};

// ---------------------------------------------------------------- types

/// Chemin de dépôt déjà validé (§2.3). Seul constructeur : `RepoPath::parse`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoPath(String);
impl RepoPath {
    /// `raw` = partie du chemin HTTP entre le premier `/` et `.git`, non décodée.
    pub fn parse(raw: &str) -> Option<RepoPath>;
    pub fn as_str(&self) -> &str;
    pub fn segments(&self) -> impl Iterator<Item = &str>;
}

/// Ce que la passerelle sait de la requête avant toute décision.
pub struct RequestTarget<'a> {
    pub host: &'a str,            // en-tête Host, pour le journal seulement
    pub repo_path: &'a RepoPath,  // ex. "acme/company-brain"
}

/// Identité prouvée par le fournisseur d'identité.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedIdentity {
    /// Identifiant utilisé dans les fichiers de droits. `^[a-z0-9][a-z0-9._-]*$`, sans préfixe `agent-`.
    pub person: String,
    /// Identifiant brut du sujet chez le fournisseur (revendication `sub`). Clerk : `user_…`.
    /// Non vide, 255 octets au plus, sans caractère de contrôle. Jamais utilisé dans les droits.
    pub external_subject: String,
}

pub enum Verdict {
    Person(AuthenticatedIdentity),
    Refused(String),      // → 401 + WWW-Authenticate ; motif au journal seulement
    Unavailable(String),  // → 503 sans WWW-Authenticate
}

/// Le dépôt servi.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TenantContext {
    /// Identifiant de l'espace de travail. `^[a-z0-9][a-z0-9-]{0,63}$`.
    /// "default" en mono-locataire, UUID en SaaS. Clé de cache et nom de dossier.
    pub id: String,
    /// Chemin du dépôt chez josh et dans l'amont, sans ".git". En SaaS : "owner/repo" en minuscules.
    pub repo: String,
    /// Seule branche servie. Validée par `valid_branch`.
    pub branch: String,
}
impl TenantContext {
    /// Clé de tous les caches du cœur : "<id>\u{0}<repo>".
    pub fn cache_key(&self) -> RepoKey;
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoKey(Arc<str>);

/// Accès préparé à l'amont, opaque pour le cœur.
#[derive(Clone)]
pub struct UpstreamAccess {
    /// Valeur complète de l'en-tête `Authorization` que josh enverra à l'amont. `None` = sans authentification.
    pub authorization: Option<String>,
}
// `Debug` écrit à la main : n'affiche jamais la valeur, seulement `authorization: <présent|absent>`.

pub struct Resolution { pub tenant: TenantContext, pub upstream: UpstreamAccess }

pub enum TenantError {
    Unknown,              // → 404 uniforme (§2.4)
    Unavailable(String),  // → 503 ; motif au journal seulement
}

/// Document de découverte RFC 9728 (/.well-known/oauth-protected-resource) :
/// il dit au client `gfct` où se connecter.
pub struct ProtectedResourceMetadata {
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub gitfacet_cli_client_id: Option<String>,
    pub gitfacet_cli_client_secret: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoshOp { Read /* clone, fetch, lecture des règles */, Write /* push */ }

pub enum JoshError {
    Busy,                 // → 503 + Retry-After: 5
    Unavailable(String),  // → 503
}

/// Bail sur un josh prêt. Tant qu'il vit : pas d'arrêt du processus, pas de suppression
/// de son dossier, et (pour `Write`) pas de regroupement des paquets.
pub struct JoshLease {
    pub base_url: String,             // ex. "http://127.0.0.1:18003", sans "/" final
    /// État du durcissement de CE processus josh (inconnu, vérifié, dangereux). Ancien `App.josh`.
    pub hardening: Arc<AtomicU8>,
    // privé : garde d'opération (§2.7) et fonction de libération appelée à la destruction.
}
impl JoshLease {
    pub fn new(base_url: String, hardening: Arc<AtomicU8>) -> Self;
    pub fn with_op(self, guard: OpGuard) -> Self;
    pub fn on_release(self, f: Box<dyn FnOnce() + Send + Sync>) -> Self;
}

/// Tout ce qu'il faut pour parler d'un dépôt à josh pendant une requête.
pub struct RepoSession {
    pub tenant: TenantContext,
    pub upstream: UpstreamAccess,
    pub josh: JoshLease,
}
impl RepoSession {
    pub fn repo_url(&self) -> String;                              // "{base}/{repo}.git"
    pub fn pinned_url(&self, head: &str, filter: &str) -> String;  // "{base}/{repo}.git@{head}{filter}.git"
    pub fn graphql_url(&self) -> String;                           // "{base}/~/graphql/{repo}.git"
}

pub struct RightsLogEntry { pub filtered: String, pub original: String, pub parents: Vec<String> }
pub struct CommitRenames { /* déplacé tel quel depuis acl_store.rs */ }

// ----------------------------------------------------------- interfaces

pub trait IdentityProvider: Send + Sync {
    /// Nom écrit dans le journal ("dev", "oidc").
    fn name(&self) -> &'static str;
    /// Seule question posée : qui a fait cette requête ?
    fn identify(&self, basic_user: &str, secret: &str) -> impl Future<Output = Verdict> + Send;
    /// Utilisé par /ready (clés publiques chargées, etc.).
    fn is_ready(&self) -> impl Future<Output = bool> + Send;
    /// `public_origin` = origine publique de la passerelle ("https://git.gitfacet.com").
    /// `None` → 404 (cas de "dev").
    fn discovery(&self, public_origin: &str) -> Option<ProtectedResourceMetadata>;
}

pub trait TenantResolver: Send + Sync {
    /// Nom écrit dans le journal ("single", "saas").
    fn name(&self) -> &'static str;
    /// Appelée APRÈS l'identification. Rend le dépôt et l'accès amont, ou `Unknown`
    /// si le dépôt n'existe pas ou si cette identité n'y a pas droit (indistinguables).
    fn resolve(&self, target: &RequestTarget<'_>, identity: &AuthenticatedIdentity)
        -> impl Future<Output = Result<Resolution, TenantError>> + Send;
    /// L'amont a refusé l'accès (401 ou 403) avec l'accès fourni : oublier tout jeton en cache.
    fn upstream_denied(&self, tenant: &TenantContext) -> impl Future<Output = ()> + Send;
    /// Pour /ready. `Ok(Some(r))` : un dépôt fixe à sonder (mono-locataire).
    /// `Ok(None)` : pas de dépôt fixe, la source des locataires répond (SaaS).
    fn probe(&self) -> impl Future<Output = Result<Option<Resolution>, TenantError>> + Send;
}

pub trait UpstreamBackend: Send + Sync {
    fn kind(&self) -> &'static str;  // "github", "local-git"
    fn access(&self, tenant: &TenantContext)
        -> impl Future<Output = anyhow::Result<UpstreamAccess>> + Send;
}

pub trait JoshRuntime: Send + Sync {
    fn name(&self) -> &'static str;  // "static", "pool"
    fn lease(&self, tenant: &TenantContext, op: JoshOp)
        -> impl Future<Output = Result<JoshLease, JoshError>> + Send;
    /// Pour /ready, sans démarrer de processus.
    fn is_ready(&self) -> impl Future<Output = bool> + Send;
    /// Arrêt propre de tout ce que l'implémentation a lancé.
    fn shutdown(&self) -> impl Future<Output = ()> + Send;
}

/// Ancien `RulesSource`, avec la session de dépôt en premier paramètre.
/// Les cinq dernières méthodes gardent leurs implémentations par défaut actuelles.
pub trait PolicyStore: Send + Sync {
    fn head(&self, s: &RepoSession)
        -> impl Future<Output = anyhow::Result<String>> + Send;
    fn rules_files(&self, s: &RepoSession, head: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn rights_log(&self, s: &RepoSession, head: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<RightsLogEntry>>> + Send;
    fn rules_files_of(&self, s: &RepoSession, filtered: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn first_parent_history(&self, s: &RepoSession, from: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<(String, Vec<String>)>>> + Send;
    fn exact_renames_at(&self, s: &RepoSession, from: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<CommitRenames>>> + Send;
    fn all_paths_at(&self, s: &RepoSession, head: &str)
        -> impl Future<Output = anyhow::Result<Vec<String>>> + Send;
}
```

**`AclStore<P: PolicyStore>`** déménage dans `gitacl-core` avec `Bounded`, `RulesError`, `ViewError`. Trois changements :

1. Chaque méthode publique (`head`, `rules_at`, `view_at`, `rights_files_at`, `all_paths_at`) prend `&RepoSession` en premier paramètre.
2. Chaque cache (`by_head`, `by_tree`, `views`, `histories`, `states`, `chains`) reçoit `RepoKey` en tête de clé. Les tailles maximales restent globales.
3. Le verrou de chargement unique (`loading`) devient un verrou par `RepoKey` (table bornée à 1024 entrées) : un dépôt lent ne bloque plus les autres.

**Bibliothèque `gitacl_gateway`** (`server/crates/gateway/src/lib.rs`) :

```rust
pub struct GatewayConfig {
    pub listen: std::net::SocketAddr,     // GITACL_LISTEN, sinon PORT, sinon 0.0.0.0:8080
    pub state_dir: std::path::PathBuf,    // GITACL_STATE_DIR
    pub public_url: Option<String>,       // PUBLIC_URL (origine publique, sans "/" final)
    pub max_file_bytes: u64,              // GITACL_MAX_FILE_BYTES
    pub max_push_bytes: u64,              // GITACL_MAX_PUSH_BYTES
}
impl GatewayConfig { pub fn from_env() -> anyhow::Result<Self>; }

pub struct Gateway<T, I, P, J> {
    pub cfg: GatewayConfig,
    pub tenants: T,
    pub identity: I,
    pub policy: gitacl_core::AclStore<P>,
    pub josh: J,
    pub http: reqwest::Client,
}

/// Écoute, sert, s'arrête proprement sur SIGINT et SIGTERM, puis appelle `josh.shutdown()`.
pub async fn serve<T, I, P, J>(gw: Gateway<T, I, P, J>) -> anyhow::Result<()>
where T: TenantResolver + 'static, I: IdentityProvider + 'static,
      P: PolicyStore + 'static, J: JoshRuntime + 'static;

/// Un josh fixe, joint par GITACL_JOSH_URL. Entretien des paquets si GITACL_JOSH_DIR est défini (§2.7).
pub struct StaticJosh { /* … */ }
impl StaticJosh { pub fn from_env(maintenance: Arc<PackMaintenance>) -> anyhow::Result<Self>; }
impl JoshRuntime for StaticJosh { /* … */ }
```

`proxy.rs`, `push.rs`, `pktline.rs` restent dans `gateway`. `App<S>` devient `Gateway<T, I, P, J>`. Le cache `announced` reçoit `RepoKey` en tête de clé.

**Constructeurs des modules** (contrat du lot A, consommé par le lot B) :

| Module | Type public | Constructeur |
|---|---|---|
| `gitacl-identity-dev` | `Dev` | `Dev::new() -> Dev` |
| `gitacl-identity-oidc` | `Oidc`, `OidcConfig` | `Oidc::from_env() -> anyhow::Result<Oidc>` |
| `gitacl-tenant-single` | `SingleTenantResolver<U>` | `SingleTenantResolver::from_env(upstream: U) -> anyhow::Result<Self>` |
| `gitacl-upstream-github` | `GithubToken` | `GithubToken::from_env() -> anyhow::Result<Self>` |
| `gitacl-upstream-local-git` | `LocalGit` | `LocalGit::from_env() -> anyhow::Result<Self>` |
| `gitacl-policy-josh` | `JoshPolicy` | `JoshPolicy::new(state_dir: PathBuf, http: reqwest::Client) -> Self` |

`main.rs` de `git-acl-gateway` reste le seul endroit qui choisit les modules de l'image OSS, avec deux `enum` de délégation : `AnyIdentity { Dev, Oidc }` et `AnyUpstream { Github, LocalGit }`.

### 2.3 Validation du chemin (première étape, avant tout appel)

Le chemin HTTP brut, **non décodé**, doit avoir la forme `/<repo_path>.git<suffixe>`.

| Élément | Règle |
|---|---|
| Suffixe | exactement `/info/refs`, `/git-upload-pack` ou `/git-receive-pack` |
| `repo_path` | 1 à 4 segments séparés par `/`, 255 octets au plus |
| Segment | `^[A-Za-z0-9._-]{1,100}$`, différent de `.` et `..`, ne commence pas par `-`, ne finit pas par `.git` |
| Interdits partout | `%`, `@`, `:`, `~`, `\`, espace, `//`, tout octet hors ASCII imprimable |

- `@`, `:` et `~` sont les caractères de la syntaxe de josh (`dépôt.git@<commit>:<filtre>.git`, `/~/graphql/`). Les refuser ici empêche toute injection de filtre.
- Un chemin non conforme reçoit `404` tout de suite, avant l'identification. Cette réponse ne dépend d'aucun état, donc ne révèle rien.
- La casse est conservée. `tenant-single` compare tel quel avec `GITACL_REPO`. `tenant-saas` exige en plus exactement deux segments, `owner` conforme à `^[a-z0-9][a-z0-9_-]{0,38}$` après passage en minuscules, et met tout en minuscules.
- `JoshPolicy` range sa copie locale des règles dans `<state_dir>/acl/<tenant.id>/<repo>.git`. La validation ci-dessus rend ce chemin sûr.

### 2.4 Chaîne de traitement HTTP

```text
0. Routes fixes        GET /healthz, GET /ready, GET /.well-known/oauth-protected-resource
1. Chemin              RepoPath::parse + route (méthode, suffixe, paramètre service)   → 404 si invalide
2. Identité            en-tête Basic absent → 401 ; IdentityProvider::identify         → 401 / 503
3. Locataire           TenantResolver::resolve(target, &identity)                      → 404 / 503
4. josh                JoshRuntime::lease(&tenant, op) ; durcissement vérifié          → 503
5. Droits              AclStore : tête H, règles à H, vue de la personne               → 403 / 503
6. Relais              lecture : @H<filtre>.git ; push : contrôles puis écriture       → 200
```

**Table des réponses.** Toutes portent `Cache-Control: no-store, private` et `Vary: Authorization`.

| Cas | Code | En-têtes et corps |
|---|---|---|
| Chemin invalide ou route inconnue | 404 | `git-acl: introuvable` |
| Pas d'en-tête `Authorization: Basic` | 401 | `WWW-Authenticate: Basic realm="git-acl"` |
| Jeton refusé | 401 | identique au cas précédent, octet pour octet |
| Fournisseur d'identité injoignable | 503 | sans `WWW-Authenticate` |
| Dépôt inconnu, d'une autre organisation, désactivé, ou installation suspendue | 404 | `git-acl: dépôt introuvable ou accès refusé`, identique dans les quatre cas |
| Plan de contrôle injoignable | 503 | `git-acl: service indisponible` |
| Pool saturé | 503 | `Retry-After: 5` |
| josh non durci | 503 | puis arrêt du processus (code 2), comme aujourd'hui |
| Amont refuse la lecture (401 ou 403 reçus de josh) | 502 | jamais relayé en 401 : `git` effacerait le jeton de l'utilisateur |
| Personne sans aucun droit dans ce dépôt | 403 | inchangé |

**Changement visible en mono-locataire :** une requête **sans identifiants** vers un chemin bien formé mais qui n'est pas le dépôt servi reçoit `401` au lieu de `404`. Avec identifiants valides, elle reçoit toujours `404` (scénario L13 inchangé).

**Durée de vie du bail.** Pour un clone, le corps de la réponse est transmis après le retour du gestionnaire. Le `RepoSession` est donc déplacé dans le flux du corps et détruit à la fin de la transmission. Pour un push, il vit jusqu'à la réponse finale.

**Durcissement.** `check_josh` prend un `&RepoSession` et écrit dans `session.josh.hardening`. Avec `StaticJosh`, la tâche de fond actuelle (une sonde par seconde jusqu'à vérification) utilise `tenants.probe()`. Avec `JoshPool`, la sonde tourne à la première utilisation de chaque processus, avant de servir.

**`/ready`** répond 200 si : `identity.is_ready()`, `josh.is_ready()`, et `tenants.probe()` réussit. Si `probe()` rend un dépôt fixe, la passerelle vérifie en plus, comme aujourd'hui, le durcissement et la lecture des règles à la tête.

**Découverte.** `GET /.well-known/oauth-protected-resource` appelle `identity.discovery(origine)`. L'origine vaut `PUBLIC_URL`, sinon elle est déduite de `Host` et `X-Forwarded-Proto`. Le code correspondant quitte `proxy.rs` pour `identity-oidc`.

### 2.5 Contrat d'identité étendu

**`identity-dev`** : `person` = nom d'utilisateur Basic (mêmes contrôles qu'aujourd'hui), `external_subject` = la même chaîne.

**`identity-oidc`** : mêmes contrôles qu'aujourd'hui, plus deux changements.

1. `struct Claims` gagne `sub: String`. `external_subject` = `sub`. Un `sub` vide, de plus de 255 octets ou avec un caractère de contrôle donne `Refused`.
2. Nouvelle variable `OIDC_USER_CLAIM` :

| Valeur | `person` |
|---|---|
| absente ou `email` (défaut) | partie avant `@` de l'adresse vérifiée, en minuscules (comportement actuel) |
| tout autre nom, par exemple `preferred_username` | valeur de cette revendication, en minuscules |

Dans les deux cas le résultat doit passer `is_person_id`, sinon `Refused`. Les contrôles sur `email`, `email_verified`, `hd` et `ORG_DOMAIN` ne restent obligatoires que si la revendication choisie est `email` ou si `ORG_DOMAIN` est défini.

**Compatibilité vérifiée avec le client `gfct`** (`cli/`) et l'instance Clerk `https://glorious-leech-9328.clerk.accounts.dev` :

| Point | Constat |
|---|---|
| Jeton envoyé | le jeton d'identité OAuth de Clerk, obtenu par `gfct auth login`, sans gabarit de jeton |
| `aud` (destinataire) | l'identifiant client de `gfct`, déjà ajouté d'office aux destinataires acceptés par `OIDC_CLI_CLIENT_ID` |
| `sub` | l'identifiant Clerk `user_…`, exactement ce qu'attend `USER_RE` dans `web/lib/repo-token.ts` |
| `email`, `email_verified` | présents avec les portées `openid email profile` que `gfct` demande déjà |
| Revendications annoncées par Clerk | `aud`, `email`, `email_verified`, `exp`, `iat`, `iss`, `sub`, `preferred_username`, `org_id` |
| `cli/` | aucun changement nécessaire. `--url` accepte l'adresse d'un dépôt et n'en garde que l'origine |

**Réglages de la passerelle SaaS :**

| Variable | Valeur |
|---|---|
| `IDENTITY_PROVIDER` | `oidc` |
| `OIDC_ISSUER` | `https://glorious-leech-9328.clerk.accounts.dev` (instance de développement) ; l'instance de production aura sa propre adresse |
| `OIDC_CLI_CLIENT_ID` | identifiant de l'application OAuth Clerk utilisée par `gfct` |
| `OIDC_ORG_ID` | **non défini**. L'appartenance à l'organisation est vérifiée par dépôt, par `web` |
| `ORG_DOMAIN`, `OIDC_AUDIENCES` | non définis |
| `PUBLIC_URL` | `https://git.gitfacet.com` (`https://git-staging.gitfacet.com` en préproduction) |

**Risque connu.** Avec `OIDC_USER_CLAIM=email`, deux membres d'une même organisation dont les adresses ont la même partie avant `@` (`alice@a.com` et `alice@b.com`) sont la même `person` dans les fichiers de droits. Le risque est limité à l'intérieur d'une organisation, dont l'administrateur invite lui-même les membres. `OIDC_USER_CLAIM=preferred_username` le supprime si les noms d'utilisateur sont activés dans Clerk. Voir le point ouvert O1 (§6).

**Gabarit de jeton Clerk `git-acl`.** Il ne sert plus : il n'alimentait que la page `/git-token`, supprimée (§4.6). S'il est conservé pour un autre usage, il doit porter `aud`, `email`, `email_verified` ; `sub` est ajouté d'office par Clerk.

### 2.6 Modules de l'image OSS

| Module | Rôle | Variables lues |
|---|---|---|
| `tenant-single` | un seul dépôt, espace de travail `default`. `resolve` rend `Unknown` si le chemin diffère du dépôt configuré, sinon appelle `upstream.access()` | `GITACL_REPO` (repli `GITHUB_REPO`), `GITACL_BRANCH` |
| `upstream-github` | jeton de service fixe, en-tête `Basic` avec l'utilisateur `x-access-token` par défaut | `GITACL_UPSTREAM_TOKEN` (repli `GITHUB_TOKEN`), `GITACL_UPSTREAM_USER` |
| `upstream-local-git` | serveur Git local des bancs : identifiants facultatifs, aucun défaut GitHub | `GITACL_UPSTREAM_USER`, `GITACL_UPSTREAM_TOKEN` |
| `identity-dev`, `identity-oidc` | §2.5 | `IDENTITY_PROVIDER`, `OIDC_*`, `ORG_DOMAIN` |
| `policy-josh` | `JoshPolicy` (ancien `JoshSource`) : tête par l'API GraphQL de josh, règles par `git fetch` de la vue des droits | aucune (tout vient de `RepoSession`) |
| `StaticJosh` (dans `gateway`) | un josh fixe | `GITACL_JOSH_URL` (défaut `http://127.0.0.1:8000`), `GITACL_JOSH_DIR` |

Nouvelle variable `UPSTREAM_BACKEND` : `github` (défaut) ou `local-git`. Les bancs (`tests/e2e/core/lib.sh`, `run-oidc-e2e.sh`) passent à `local-git`. Les messages d'erreur de démarrage actuels sont conservés mot pour mot, en particulier `GITACL_REPO (ou GITHUB_REPO) est obligatoire`, que `tests/ci/verify-dist-and-workflows.sh` recherche.

### 2.7 #16 — Entretien automatique des fichiers de paquet

**Composant :** `gitacl_core::maintenance::PackMaintenance`, écrit par le lot A, utilisé par `StaticJosh` (lot A) et par `JoshPool` (lot B).

```rust
pub struct MaintenanceConfig {
    pub soft_packs: usize,                    // GITACL_REPACK_SOFT_PACKS, défaut 20
    pub hard_packs: usize,                    // GITACL_REPACK_HARD_PACKS, défaut 28
    pub repack_timeout: std::time::Duration,  // GITACL_REPACK_TIMEOUT_SECS, défaut 120
    pub gate_timeout: std::time::Duration,    // attente maximale d'une opération, 30 s
    pub git_bin: std::path::PathBuf,          // GITACL_GIT_BIN, défaut "git"
}
impl MaintenanceConfig { pub fn from_env() -> anyhow::Result<Self>; }

pub struct PackMaintenance { /* un verrou lecteurs/écrivain par espace de travail */ }
pub struct OpGuard { /* partagé pour Write, simple compteur pour Read */ }
pub struct ExclusiveGuard { /* côté écrivain du verrou */ }
pub struct Busy;
pub struct RepackReport { pub packs_before: usize, pub packs_after: usize, pub duration: std::time::Duration }

impl PackMaintenance {
    pub fn new(cfg: MaintenanceConfig) -> Arc<Self>;
    /// Début d'une opération sur le josh de `workspace_id`, dont le dossier local est `josh_dir`.
    pub async fn enter(self: &Arc<Self>, workspace_id: &str, josh_dir: &Path, op: JoshOp)
        -> Result<OpGuard, Busy>;
    /// Exclusivité sur l'espace de travail, pour arrêter son josh ou supprimer son dossier.
    pub async fn exclusive(self: &Arc<Self>, workspace_id: &str) -> ExclusiveGuard;
    /// Compte les paquets et regroupe si le seuil est atteint. Appelée à la fin de chaque opération.
    pub async fn maintain(self: &Arc<Self>, workspace_id: &str, josh_dir: &Path)
        -> anyhow::Result<Option<RepackReport>>;
    pub fn forget(&self, workspace_id: &str);
}
```

**Commande exacte**, celle vérifiée dans [`tests/phase0/README.md`](../../tests/phase0/README.md) (scénarios 19 et 20), lancée avec le même utilisateur que josh :

```text
GIT_ALTERNATE_OBJECT_DIRECTORIES=<josh_dir>/mirror/objects \
  git -C <josh_dir>/overlay repack -d -n -l --cruft --no-write-bitmap-index -q
```

- `<josh_dir>` est le dossier passé à `josh-proxy --local`.
- La variable d'environnement déclare le dépôt miroir de josh comme réserve d'objets ; sans elle, un regroupement pendant une requête échoue parfois.
- `git repack -a -d` sans `--cruft` est interdit : le dépôt interne n'a aucune branche, ses objets seraient supprimés. Un test unitaire vérifie que la ligne de commande construite contient `--cruft` et ne contient pas `-a`.
- josh garde son option `--gc` (regroupement au démarrage puis toutes les 60 minutes). Elle ne suffit pas seule : environ 16 pushs dépassent la limite entre deux passages.

**Stratégie quand un josh est actif.** Le regroupement se fait à chaud, sans arrêter josh. Règles :

| N° | Règle |
|---|---|
| 1 | **Comptage.** À la fin de chaque opération (destruction du bail), `maintain` compte les `.pack` de `<josh_dir>/overlay/objects/pack`. Le client n'attend pas ce comptage. |
| 2 | **Seuil souple (20).** Un regroupement est planifié. Un seul à la fois par espace de travail. |
| 3 | **Exclusion des pushs.** Chaque push tient le verrou en mode partagé pendant tout son traitement. Le regroupement prend le mode exclusif : il attend la fin des pushs en cours, et les pushs suivants attendent la fin du regroupement. |
| 4 | **Lectures non bloquées.** Clones, fetchs et lectures de règles ne prennent pas le verrou. C'est le cas vérifié en phase 0. |
| 5 | **Seuil dur (28).** Toute nouvelle opération sur cet espace de travail, lecture comprise, attend la fin du regroupement, 30 s au plus, puis reçoit `503` avec `Retry-After: 5`. La marge entre 28 et 32 couvre les opérations déjà en cours. |
| 6 | **Échec ou dépassement de 120 s.** Le processus `git` est tué, le verrou rendu, une ligne `ALERTE entretien` écrite. Nouvel essai au plus tôt 30 s après. Aucun repli sur une autre commande. |
| 7 | **Cycle de vie.** Arrêter un josh ou supprimer son dossier exige `exclusive()` et aucun bail en cours. Un regroupement ne tourne donc jamais sur un dossier en cours de suppression. |
| 8 | **Autres espaces de travail.** Un verrou par espace de travail : le regroupement de A ne retarde aucune opération de B. |
| 9 | **Journal.** Une ligne par regroupement : espace de travail, paquets avant, paquets après, durée. |

**Où c'est actif :**

| Assemblage | Dossier | Entretien |
|---|---|---|
| Image OSS tout-en-un | `entrypoint.sh` exporte `GITACL_JOSH_DIR="$josh_dir"` | oui |
| Image OSS « composée » ou bancs (josh dans un autre conteneur) | `GITACL_JOSH_DIR` absent | non ; avertissement au démarrage ; `josh_repack` de `tests/e2e/core/lib.sh` reste |
| Image SaaS | `<JOSH_POOL_CACHE_DIR>/<workspace_id>` | oui, par espace de travail |

**Dépôt miroir.** Seul `overlay` est concerné par la limite des 32 paquets selon la phase 0. Le lot A mesure pendant le test d'endurance le nombre de paquets de `<josh_dir>/mirror` ; s'il dépasse 20, il le signale dans son rapport sans inventer de commande non vérifiée.

**Test d'endurance** (`tests/e2e/run-endurance.sh`, lot A) : image OSS tout-en-un devant l'amont local des bancs, 45 pushs et 45 clones enchaînés. Attendus : tous réussissent, jamais plus de 28 paquets, au moins un regroupement au journal, aucune occurrence de `slotmap`.

### 2.8 #23 — Refus de l'amont : droits ou conflit

**Constat.** Aujourd'hui tout échec de l'écriture vers l'amont donne au client `amont : le dépôt amont a refusé l'écriture : réessayez après git pull --rebase`, même quand le jeton de service est en lecture seule.

**Classement**, fonction pure dans `acl::push_policy` :

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpstreamFailure { Conflict, Denied, Rejected, Unknown }

/// `stderr` : sortie d'erreur du `git push` vers josh. `head_moved` : la tête a changé pendant le push.
pub fn classify_upstream_failure(stderr: &str, head_moved: bool) -> UpstreamFailure;

pub const UPSTREAM_DENIED: &str =
    "la passerelle n'a pas le droit d'écrire dans le dépôt amont : prévenez l'administrateur, réessayer n'y changera rien";
pub const UPSTREAM_REJECTED: &str =
    "le dépôt amont a rejeté ce push par une de ses règles (branche protégée, contrôle obligatoire) : prévenez l'administrateur";
// Code::Amont.explanation() devient :
//   "le dépôt amont n'a pas enregistré l'écriture : réessayez, puis prévenez l'administrateur si l'échec persiste"
// MAIN_MOVED est inchangé.
```

Règles, dans cet ordre, sur `stderr` passé en minuscules :

| Ordre | Condition | Résultat | Explication envoyée au client |
|---|---|---|---|
| 1 | `head_moved` | `Conflict` | `MAIN_MOVED` (`… faites git pull --rebase puis poussez à nouveau`) |
| 2 | contient `write access to repository not granted`, `permission denied`, `permission to … denied`, `authentication failed`, `invalid username or password`, `bad credentials`, `resource not accessible by integration`, `returned error: 401`, `returned error: 403` | `Denied` | `UPSTREAM_DENIED` |
| 3 | contient `non-fast-forward`, `fetch first`, `stale info`, `cannot lock ref` | `Conflict` | `MAIN_MOVED` |
| 4 | contient `protected branch`, `gh006`, `gh013`, `repository rule violations`, `refusing to allow`, `hook declined`, `push declined` | `Rejected` | `UPSTREAM_REJECTED` |
| 5 | sinon | `Unknown` | explication par défaut de `Code::Amont` |

**Ce que voit le client.** Toujours une seule ligne `git-acl: refusé : refs/heads/main : amont : <explication>`. Le code reste `amont` dans les quatre cas. Le texte de l'amont n'est jamais relayé.

**Ce que voit l'opérateur.** Une ligne de journal avec l'espace de travail, le dépôt et `cause=conflit|droits|rejet|inconnu`. Pour `droits`, le niveau est `error` et le message commence par `ALERTE configuration amont`. La sortie brute de `git` n'apparaît qu'au niveau `debug`, après masquage des identifiants dans les adresses (`://…@`) et de tout en-tête `Authorization`.

**Effet en SaaS.** Sur `Denied`, et sur tout `401`/`403` reçu de josh pendant une lecture, la passerelle appelle `tenants.upstream_denied(&tenant)` : le jeton en cache est oublié et la requête suivante en demande un neuf.

**Compatibilité des bancs.** R5 (le crochet de l'amont écrit `Write access to repository not granted: …`) tombe en `Denied` : la sortie contient toujours `git-acl: refusé : refs/heads/main : amont :` et aucune fuite. C12 et X15 cherchent `refusé : refs/heads/main : amont` et restent verts. Le lot A ajoute à R5 la vérification que la sortie ne contient pas `pull --rebase`.

### 2.9 #17 — Catalogue de scénarios

**Vérité de référence :** `tests/e2e/core/lib.sh::seed_all` construit la variante par `seed_build "$WORK/seed-sans-all" $'version: 2\ngrants: {}' ""`. Le troisième argument vide retire aussi la ligne `"@all": read` de `rh/.permissions`.

**Correction de `tests/e2e/SCENARIOS.md`**, sans toucher à `run-core.sh` :

| Ligne actuelle | Correction |
|---|---|
| §2.1, lignes `prestataire` et `fantome` : « variante sans `@all` à la racine » | « variante sans `@all` » |
| §2.3, encadré « Variante sans `@all` à la racine (`/.permissions` avec `grants: {}` …) » | « Variante sans `@all` : `/.permissions` avec `grants: {}` **et** `rh/.permissions` sans la ligne `"@all": read`, utilisée uniquement par L03, L08, A05 (`reset_depot sans-all`) » ; le tableau des droits attendus de la variante est recalculé avec ces deux fichiers |
| L03, L08, A05 | la mention « (variante sans @all) » reste ; les résultats attendus ne changent pas |

Critère : `grep -c 'sans `@all` à la racine' tests/e2e/SCENARIOS.md` rend 0, et le commentaire de `lib.sh` (ligne 110) est aligné sur la même formulation.

### 2.10 Ordre de migration du lot A

| Jalon | Contenu | Vérification |
|---|---|---|
| A1 | `server/Cargo.toml` avec les motifs `crates/*` et `modules/*` ; `gitacl-core` complet (§2.2, §2.7) ; squelettes vides de `modules/josh-pool`, `modules/tenant-saas`, `crates/saas` ; `Cargo.lock` | `cargo build --locked --workspace` |
| A2 | Bibliothèque `gitacl_gateway` générique (`Gateway`, `serve`, `StaticJosh`), nouvel ordre de la chaîne (§2.4) | `cargo test --locked` |
| A3 | Modules `identity-*`, `policy-josh`, `tenant-single`, `upstream-*` ; `main.rs` d'assemblage ; fonctionnalités Cargo | bancs `run-core.sh` et `run-oidc-e2e.sh` |
| A4 | #16 (branchement dans `StaticJosh`, `entrypoint.sh`, test d'endurance), #23, #17 | §2.7, §2.8, §2.9 |
| A5 | `dist/assemble.sh` copie `server/modules` ; déplacement de `examples/company-repo/` vers `server/crates/acl/tests/fixtures/company-repo/` ; documentation, ADR-007, `ci.yml` | job `dist-docker-build` |

Le lot B démarre sur A1 pour ses deux modules, et sur A2 pour son binaire.

---

## 3. Partie 2 — `tenant-saas` et `JoshPool` (#15)

### 3.1 `ClerkSaasResolver` (`gitacl-tenant-saas`)

Implémente `TenantResolver`. Nom : `saas`.

**Configuration :**

| Variable | Défaut | Règle |
|---|---|---|
| `GITFACET_CONTROL_URL` | obligatoire | origine de `web`, ex. `http://web.railway.internal:3000`. `https` exigé, sauf hôte en `.railway.internal`, hôte local, ou `GITFACET_CONTROL_ALLOW_HTTP=1` |
| `INTERNAL_API_SECRET` | obligatoire | 32 caractères au moins, sinon refus de démarrer |
| `GITFACET_MEMBERSHIP_TTL_SECS` | 60 | 1 à 300 |
| `GITFACET_TOKEN_TTL_SECS` | 2700 (45 min) | 60 à 2700 |
| `GITFACET_CONTROL_TIMEOUT_MS` | 3000 | un seul nouvel essai sur erreur réseau |

**Algorithme de `resolve(target, identity)` :**

1. Normaliser le dépôt (§2.3 : deux segments, minuscules). Échec → `Unknown`, sans appel réseau.
2. `identity.external_subject` doit valider `^user_[A-Za-z0-9]+$`. Sinon → `Unknown`, sans appel réseau.
3. Chercher `(external_subject, repo)` dans le cache des appartenances. Entrée négative fraîche → `Unknown`.
4. Entrée positive fraîche : chercher `(workspace_id, repo)` dans le cache des jetons. Jeton frais → `Resolution`, sans appel réseau.
5. Sinon, `POST /api/internal/repo-token` (§4.5), puis mise à jour des deux caches.

**Les deux caches, en mémoire vive seulement :**

| Cache | Clé | Valeur | Durée de vie | Taille maximale |
|---|---|---|---|---|
| Appartenances | `(external_subject, repo)` | `workspace_id`, branche, ou « refusé » | 60 s (positif), 10 s (négatif) | 10 000 |
| Jetons amont | `(workspace_id, repo)` | en-tête `Authorization` prêt, échéance | le plus court entre 45 min et `expires_at` moins 5 min | 2 000 |

- Le cache des jetons n'est consulté qu'après une appartenance positive fraîche. Un jeton en cache ne donne donc jamais accès à quelqu'un dont l'appartenance n'a pas été revérifiée depuis plus de 60 s.
- **Délai de révocation : 60 s au plus** (retrait d'un membre, dépôt désactivé, installation suspendue ou supprimée).
- `upstream_denied(tenant)` retire l'entrée `(workspace_id, repo)` du cache des jetons et marque que le prochain appel portera `"refresh": true`.
- Aucun jeton n'est écrit sur disque ni au journal. Le type interne du jeton n'implémente ni `Debug` ni `Display`.
- Deux requêtes simultanées pour la même clé partagent un seul appel réseau.

**`probe()`** : `GET {GITFACET_CONTROL_URL}/api/health`. 200 → `Ok(None)`. Sinon `Err(Unavailable)`.

**Correspondance des réponses de `web` :**

| Réponse de `web` | Résultat |
|---|---|
| 200 | `Resolution` (après validation de `workspace_id`, `repo` identique à la demande, `branch` valide) |
| 403 | `Unknown` + entrée négative |
| 400 | `Unknown` + ligne `error` au journal (défaut de la passerelle) |
| 401 | `Unavailable` + `ALERTE` (secret partagé incohérent) |
| 503, délai dépassé, erreur réseau, réponse illisible | `Unavailable` |

### 3.2 `JoshPool` (`gitacl-josh-pool`)

Implémente `JoshRuntime`. Nom : `pool`. Un processus `josh-proxy` par espace de travail actif.

**Configuration :**

| Variable | Défaut | Rôle |
|---|---|---|
| `JOSH_POOL_MAX_WORKERS` | 1 | nombre maximal de processus josh simultanés (1 à 64). L'image SaaS fixe 4 |
| `JOSH_POOL_CACHE_DIR` | `/cache/josh` | racine ; un sous-dossier `<workspace_id>` par espace de travail |
| `JOSH_POOL_IDLE_SECS` | 600 | durée d'inactivité avant arrêt d'un processus |
| `JOSH_POOL_BASE_PORT` | 18000 | l'emplacement `i` écoute sur `127.0.0.1:<base + i>` |
| `JOSH_POOL_DISK_HIGH_PCT` | 80 | seuil de déclenchement du nettoyage du disque |
| `JOSH_POOL_DISK_LOW_PCT` | 60 | seuil d'arrêt du nettoyage |
| `JOSH_POOL_DISK_CRITICAL_PCT` | 95 | au-delà, refus de créer un nouveau dossier |
| `JOSH_POOL_SPAWN_TIMEOUT_SECS` | 30 | délai de démarrage d'un processus |
| `JOSH_POOL_ACQUIRE_TIMEOUT_SECS` | 20 | attente maximale d'un emplacement libre |
| `JOSH_POOL_STOP_GRACE_SECS` | 10 | délai entre l'arrêt demandé et l'arrêt forcé |
| `JOSH_PROXY_BIN` | `/usr/bin/josh-proxy` | binaire lancé |
| `JOSH_REMOTE` | `https://github.com` | amont passé à `--remote` |

**Lancement d'un processus :**

```text
<JOSH_PROXY_BIN> --local <cache_dir>/<workspace_id> --remote <JOSH_REMOTE> --port <base + emplacement> --gc
```

- Environnement vidé puis reconstruit : `PATH`, `HOME`, `RUST_LOG`, et les trois réglages de durcissement actuels d'`entrypoint.sh` (`GIT_CONFIG_COUNT=3`, `uploadpack.allowAnySHA1InWant`, `allowReachableSHA1InWant`, `allowTipSHA1InWant` à `false`). Aucun secret.
- Le processus est lancé dans son propre groupe, pour que l'arrêt atteigne aussi les `git` qu'il a lancés.
- Avant le lancement, le pool vérifie que le port de l'emplacement est libre. Port occupé → `ALERTE`, emplacement mis de côté, emplacement suivant.
- Prêt = le port accepte une connexion. Le durcissement est vérifié par la passerelle à la première utilisation (§2.4).

**États d'un processus :** `Démarrage → Prêt → Arrêt en cours → (emplacement libre)`.

**Algorithme de `lease(tenant, op)` :**

1. Valider `tenant.id` (`^[a-z0-9][a-z0-9-]{0,63}$`). Sinon `Unavailable`.
2. Processus `Prêt` pour cet espace de travail : compteur d'utilisations +1, date de dernier usage mise à jour.
3. Processus en `Démarrage` : attendre la fin de ce démarrage, puis étape 2. Un seul démarrage par espace de travail.
4. Aucun processus : prendre un emplacement libre et démarrer, hors de tout verrou global.
5. Aucun emplacement libre : choisir le processus `Prêt` sans utilisation en cours le plus anciennement utilisé, l'arrêter, reprendre son emplacement.
6. Tous occupés : attendre une libération pendant `JOSH_POOL_ACQUIRE_TIMEOUT_SECS`, puis `Busy`.
7. Appeler `maintenance.enter(id, dossier, op)` (§2.7). `Busy` se propage.
8. Rendre un `JoshLease` dont la destruction décrémente le compteur, met à jour la date de dernier usage sur disque (fichier `<dossier>/.gitfacet-last-used`) et déclenche `maintenance.maintain`.

**Arrêt d'un processus** (inactivité, reprise d'emplacement, nettoyage du disque, arrêt du service) : exclusivité `maintenance.exclusive(id)`, compteur d'utilisations à zéro, signal d'arrêt au groupe, attente de `JOSH_POOL_STOP_GRACE_SECS`, arrêt forcé si besoin. Le dossier reste sur disque : le prochain démarrage repart du cache.

**Arrêt sur inactivité.** Une tâche passe toutes les 30 s et arrête tout processus sans utilisation depuis `JOSH_POOL_IDLE_SECS`. Un espace de travail inactif ne consomme alors plus de mémoire vive.

**Nettoyage du disque.** Une tâche mesure toutes les 60 s l'occupation du volume qui porte `JOSH_POOL_CACHE_DIR`.

1. Occupation au-dessus du seuil haut : lister les dossiers d'espaces de travail, du plus anciennement utilisé au plus récent (date du fichier `.gitfacet-last-used`).
2. Ignorer ceux qui ont une utilisation en cours.
3. Pour chacun : arrêter son processus s'il existe, sous exclusivité renommer le dossier en `.trash-<id>-<horodatage>`, puis le supprimer en tâche de fond.
4. S'arrêter dès que l'occupation passe sous le seuil bas.
5. Au-dessus du seuil critique, toute demande pour un espace de travail **sans dossier existant** reçoit `Unavailable` et une `ALERTE` est écrite.

La mesure du disque passe par une petite interface interne (`DiskProbe`) pour pouvoir simuler un disque plein dans les tests unitaires.

**Au démarrage du service :** supprimer les dossiers `.trash-*`, ignorer avec un avertissement tout dossier dont le nom n'est pas un identifiant valide.

**`is_ready()`** : le dossier racine est accessible en écriture, `JOSH_PROXY_BIN` est exécutable, l'occupation du disque est sous le seuil critique. Aucun processus n'a besoin de tourner.

**Risque résiduel.** `josh-proxy` n'a pas d'option pour choisir son adresse d'écoute : il écoute sur toutes les interfaces du conteneur. Sur Railway, seul le port de la passerelle est publié sur Internet, mais les autres services du même projet peuvent joindre les ports de josh par le réseau privé. Voir le point ouvert O4.

### 3.3 Isolation des caches

| Cache | Clé | Borne | Durée de vie | Sur disque |
|---|---|---|---|---|
| Règles et vues (`AclStore`) | `(espace de travail, dépôt, commit)` | tailles actuelles, globales | aucune (un commit ne change pas) | non |
| Annonces (`announced`) | `(espace de travail, dépôt, personne, …)` | 4096 | 300 s | non |
| Copie locale des règles (`JoshPolicy`) | dossier `<state_dir>/acl/<espace de travail>/<dépôt>.git` | — | durée du conteneur | oui, dossier temporaire |
| Appartenances | `(sujet, dépôt)` | 10 000 | 60 s / 10 s | non |
| Jetons amont | `(espace de travail, dépôt)` | 2 000 | 45 min au plus | **jamais** |
| Clés publiques du fournisseur d'identité | émetteur | une par émetteur | rechargement sur clé inconnue | non |
| Cache de josh | dossier `<cache_dir>/<espace de travail>` | seuils du disque | jusqu'au nettoyage | oui, volume |
| Réponses HTTP | — | — | `no-store, private` + `Vary: Authorization` | — |

Deux espaces de travail ne peuvent pas partager un dépôt : `workspace_repos.github_repo` est unique.

### 3.4 Binaire et image SaaS

**`server/crates/saas/src/main.rs`** assemble : `ClerkSaasResolver` + `Oidc` (ou `Dev` avec la fonctionnalité `identity-dev`) + `JoshPolicy` + `JoshPool`, puis appelle `gitacl_gateway::serve`.

- `IDENTITY_PROVIDER=dev` sans la fonctionnalité `identity-dev` → arrêt avec `module absent de cette image : identity-dev`.
- `OIDC_ORG_ID` défini → arrêt avec un message expliquant qu'il doit rester vide en SaaS.

**`dist/Dockerfile.saas`** (contexte : racine du dépôt) : mêmes images de base épinglées que `dist/Dockerfile` (Rust pour la construction, `joshproject/josh-proxy` pour l'exécution), argument `CARGO_FEATURES` vide par défaut, point d'entrée `dist/saas/entrypoint.sh`.

**`dist/saas/entrypoint.sh`** : ne lance pas josh. Il prépare le volume puis lance `gitfacet-saas`. Les volumes Railway sont montés avec le compte `root` : le script démarre en `root`, donne `/cache/josh` à l'utilisateur `git`, puis abandonne ses droits avant de lancer le binaire. Si l'image de josh n'offre pas d'outil pour abandonner les droits, le lot B en installe un dans l'image et le signale dans son rapport.

### 3.5 Santé

| Route | Image OSS | Image SaaS |
|---|---|---|
| `/healthz` | 200 si le processus répond | idem |
| `/ready` | josh durci + identité prête + règles lisibles à la tête | identité prête + `web` répond sur `/api/health` + pool prêt (§3.2) |

### 3.6 Topologie Railway

| Service | Image | Domaine public | Stockage | Contrôle de santé |
|---|---|---|---|---|
| `gateway` | `dist/Dockerfile.saas` | `git.gitfacet.com` (préproduction : `git-staging.gitfacet.com`) | volume monté sur `/cache/josh` | `/ready` |
| `web` | `web/Dockerfile` | `gitfacet.com` (préproduction : `staging.gitfacet.com`) | aucun | `/api/health` |
| Postgres | géré par Railway | aucun | géré | — |

- `gateway` appelle `web` par `http://web.railway.internal:3000`. `web` doit écouter sur `::` (le réseau privé de Railway est en IPv6).
- `gateway` reste à une seule instance : un volume Railway ne se partage pas.
- `DATABASE_URL` n'est donné qu'à `web`. `INTERNAL_API_SECRET` est donné aux deux, avec la même valeur.
- Préproduction et production sont deux environnements Railway distincts, chacun avec sa propre GitHub App (§4.3.1) et ses propres secrets.
- Les fichiers de déploiement continu du SaaS relèvent de #13, hors des trois lots.

### 3.7 Étape d'intégration après fusion des lots A et B

Hors lots, à faire par l'orchestrateur une fois A et B fusionnés : brancher `JoshPool` (un seul processus) dans `git-acl-gateway` quand `GITACL_JOSH_URL` est absent, et retirer le lancement de josh d'`entrypoint.sh`. Fichiers touchés : `server/crates/gateway/Cargo.toml`, `server/crates/gateway/src/main.rs`, `dist/entrypoint.sh`, `dist/Dockerfile`. Critère : `tests/ci/verify-dist-and-workflows.sh` et `tests/e2e/run-endurance.sh` verts.

---

## 4. Partie 3 — Plan de contrôle `web/`, Postgres et GitHub App

### 4.1 Postgres : de Neon à `pg`

- Retirer `@neondatabase/serverless`, ajouter `pg` (et `@types/pg` en développement).
- `web/lib/server/db.ts` expose un seul groupe de connexions par processus (`max: 5`, délai de connexion 5 s, fermeture des connexions inactives après 30 s) et deux fonctions : `query(text, params)` et `withTransaction(fn)`.
- Le chiffrement de la connexion se règle dans `DATABASE_URL` (`?sslmode=require` pour une adresse publique, rien pour l'adresse privée `postgres.railway.internal`).
- Toute requête utilise des paramètres (`$1`, `$2`…), jamais de concaténation.

**Lanceur de migrations `web/db/migrate.mjs`** (JavaScript simple, seule dépendance : `pg`) :

1. Prend un verrou Postgres de session (`pg_advisory_lock`) pour que deux conteneurs ne migrent pas en même temps.
2. Crée si besoin la table `schema_migrations (version text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`.
3. Lit `web/db/migrations/*.sql` par ordre de nom.
4. Fichier déjà appliqué : compare l'empreinte SHA-256. Différente → arrêt en erreur, rien n'est modifié.
5. Fichier nouveau : l'exécute dans une transaction avec l'insertion dans `schema_migrations`.
6. Code de sortie 0 si tout est à jour, non nul sinon.

Lancement : au démarrage du conteneur (`node db/migrate.mjs && node server.js`), désactivable par `GITFACET_MIGRATE_ON_START=0`, et à la main par `npm run migrate`. `0001_workspaces.sql` n'est pas modifié (il est déjà rejouable).

### 4.2 Schéma : `web/db/migrations/0002_github_installations.sql`

```sql
-- 0002 : installations de la GitHub App et rattachement des dépôts.
-- Rejouable. Le lanceur l'exécute dans une transaction.

-- 1. workspaces : une ligne par organisation Clerk (table créée en 0001).
ALTER TABLE workspaces
  ADD COLUMN IF NOT EXISTS updated_at timestamptz NOT NULL DEFAULT now();

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspaces_id_org_key') THEN
    ALTER TABLE workspaces ADD CONSTRAINT workspaces_id_org_key UNIQUE (id, clerk_org_id);
  END IF;
END $$;

-- 2. github_installations : une installation de la GitHub App sur un compte GitHub,
--    rattachée à une seule organisation Clerk.
CREATE TABLE IF NOT EXISTS github_installations (
  installation_id           bigint PRIMARY KEY CHECK (installation_id > 0),
  workspace_id              uuid   NOT NULL,
  clerk_org_id              text   NOT NULL,
  account_id                bigint NOT NULL,
  account_login             text   NOT NULL
    CHECK (account_login = lower(account_login) AND account_login ~ '^[a-z0-9][a-z0-9_-]{0,38}$'),
  account_type              text   NOT NULL CHECK (account_type IN ('Organization', 'User')),
  repository_selection      text   NOT NULL CHECK (repository_selection IN ('all', 'selected')),
  html_url                  text   NOT NULL,
  installed_by_user_id      text   NOT NULL CHECK (installed_by_user_id ~ '^user_[A-Za-z0-9]+$'),
  installed_by_github_id    bigint NOT NULL,
  installed_by_github_login text   NOT NULL,
  status                    text   NOT NULL DEFAULT 'active'
    CHECK (status IN ('active', 'suspended', 'deleted')),
  last_synced_at            timestamptz,
  last_sync_error           text,
  created_at                timestamptz NOT NULL DEFAULT now(),
  updated_at                timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT github_installations_workspace_fk
    FOREIGN KEY (workspace_id, clerk_org_id)
    REFERENCES workspaces (id, clerk_org_id) ON DELETE CASCADE,
  CONSTRAINT github_installations_id_workspace_key UNIQUE (installation_id, workspace_id)
);

CREATE INDEX IF NOT EXISTS github_installations_workspace_idx
  ON github_installations (workspace_id);

-- Un compte GitHub n'a qu'une installation vivante de l'application.
CREATE UNIQUE INDEX IF NOT EXISTS github_installations_account_live_key
  ON github_installations (account_id) WHERE status <> 'deleted';

-- 3. workspace_repos : un dépôt GitHub exposé par GitFacet (table créée en 0001).
ALTER TABLE workspace_repos
  ADD COLUMN IF NOT EXISTS github_repo_id bigint,
  ADD COLUMN IF NOT EXISTS default_branch text    NOT NULL DEFAULT 'main',
  ADD COLUMN IF NOT EXISTS private        boolean NOT NULL DEFAULT true,
  ADD COLUMN IF NOT EXISTS enabled        boolean NOT NULL DEFAULT true,
  ADD COLUMN IF NOT EXISTS updated_at     timestamptz NOT NULL DEFAULT now();

-- Les lignes d'avant la GitHub App n'ont aucune installation connue : on les désactive, sans les supprimer.
UPDATE workspace_repos r
   SET enabled = false, github_app_installation_id = NULL
 WHERE NOT EXISTS (SELECT 1 FROM github_installations i
                    WHERE i.installation_id = r.github_app_installation_id);

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_branch_check') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_branch_check
      CHECK (default_branch ~ '^[A-Za-z0-9][A-Za-z0-9._/-]{0,254}$' AND default_branch !~ '\.\.');
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_installation_fk') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_installation_fk
      FOREIGN KEY (github_app_installation_id, workspace_id)
      REFERENCES github_installations (installation_id, workspace_id) ON DELETE CASCADE;
  END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS workspace_repos_github_repo_id_key
  ON workspace_repos (github_repo_id) WHERE github_repo_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS workspace_repos_installation_idx
  ON workspace_repos (github_app_installation_id);

-- 4. Livraisons de webhook déjà traitées (GitHub peut renvoyer la même).
CREATE TABLE IF NOT EXISTS github_webhook_deliveries (
  delivery_id     text PRIMARY KEY,
  event           text NOT NULL,
  action          text,
  installation_id bigint,
  received_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS github_webhook_deliveries_received_idx
  ON github_webhook_deliveries (received_at);
```

**Garanties portées par le schéma :**

| Garantie | Contrainte |
|---|---|
| Une organisation Clerk = un espace de travail | `workspaces.clerk_org_id UNIQUE` (0001) |
| Un dépôt GitHub n'appartient qu'à un espace de travail | `workspace_repos.github_repo UNIQUE` (0001) |
| Une installation n'appartient qu'à une organisation Clerk | clé primaire `installation_id` |
| `clerk_org_id` de l'installation = celui de son espace de travail | clé étrangère à deux colonnes |
| Un dépôt et son installation sont dans le même espace de travail | clé étrangère à deux colonnes |
| Un dépôt renommé est reconnu | `github_repo_id` unique |

**Règles d'écriture :**

- Installation supprimée sur GitHub : `status = 'deleted'`, la ligne est gardée pour l'historique, ses lignes de `workspace_repos` sont supprimées (le nom du dépôt redevient libre).
- Dépôt retiré de l'installation : sa ligne est supprimée.
- `enabled` vaut `true` à la création si l'installation porte sur des dépôts choisis (`selected`), `false` si elle porte sur tous les dépôts du compte (`all`). Un administrateur l'active alors dépôt par dépôt.

### 4.3 GitHub App publique `GitFacet`

#### 4.3.1 Réglages de l'application sur GitHub

| Réglage | Valeur |
|---|---|
| Propriétaire | organisation GitHub `gitfacet` |
| Visibilité | publique (installable par tout compte) |
| Permissions de dépôt | `Contents` : lecture et écriture ; `Metadata` : lecture |
| Permission d'organisation | `Members` : lecture, seulement si la preuve du §4.3.4 l'exige (point à vérifier V1, §6) |
| Événements | `Installation target`, `Repository` (les événements `installation` et `installation_repositories` sont toujours envoyés) |
| « Demander l'autorisation de l'utilisateur pendant l'installation » | activé |
| Adresse de retour | `https://gitfacet.com/api/github/callback` |
| Adresse de webhook | `https://gitfacet.com/api/github/webhook`, avec un secret |
| Expiration des jetons utilisateur | activée |

Une GitHub App n'a qu'une adresse de webhook. La préproduction utilise donc une seconde application, `GitFacet Staging`, avec `https://staging.gitfacet.com/…`.

Limite connue : sans la permission `Workflows`, GitHub refuse un push qui modifie `.github/workflows/`. Ce refus est classé `Rejected` (§2.8).

#### 4.3.2 Routes

| Route | Méthode | Accès | Rôle |
|---|---|---|---|
| `/api/github/install` | GET | session Clerk, administrateur de l'organisation active | démarre l'installation |
| `/api/github/callback` | GET | session Clerk | termine l'installation |
| `/api/github/claim` | POST | session Clerk, administrateur | rattache une installation choisie dans une liste (§4.3.5) |
| `/api/github/webhook` | POST | signature GitHub | reçoit les événements |
| `/api/org/repos` | GET | membre de l'organisation active | liste des installations et des dépôts |
| `/api/org/repos/[id]` | PATCH | administrateur | `{ "enabled": true|false }` |
| `/api/org/installations/[installationId]/sync` | POST | administrateur | resynchronise depuis GitHub |
| `/api/org/installations/[installationId]` | DELETE | administrateur | détache l'installation de l'organisation Clerk |
| `/api/internal/repo-token` | POST | secret partagé | §4.5 |
| `/api/health` | GET | public | `SELECT 1` → 200 `{ "ok": true }`, sinon 503 |

- « Administrateur » = rôle Clerk `org:admin` dans l'organisation active. « Membre » = tout rôle.
- Toute route qui modifie (`POST`, `PATCH`, `DELETE`, hors webhook et route interne) vérifie que l'en-tête `Origin` vaut `APP_URL`.
- `web/proxy.ts` exclut de Clerk `api/internal`, `api/github/webhook` et `api/health`.
- La logique vit dans `web/lib/` sous forme de fonctions à dépendances injectées, comme `lib/repo-token.ts` aujourd'hui. Les fichiers `route.ts` ne font que brancher.

#### 4.3.3 Démarrage : `GET /api/github/install`

1. Exiger une session Clerk avec une organisation active et le rôle `org:admin`. Sinon 403.
2. Tirer un nombre aléatoire de 16 octets (`nonce`). Le poser dans un cookie `gf_install` (`HttpOnly`, `Secure`, `SameSite=Lax`, 10 minutes, chemin `/api/github`).
3. Construire le `state` : `v1.<charge>.<signature>`, où la charge est le JSON `{ "u": <id utilisateur Clerk>, "o": <id organisation Clerk>, "n": <nonce>, "e": <échéance, 10 minutes> }` encodé en base64url, et la signature un HMAC-SHA256 de `v1.<charge>` avec `GITHUB_STATE_SECRET`.
4. Rediriger vers `https://github.com/apps/<GITHUB_APP_SLUG>/installations/new?state=<state>`.

#### 4.3.4 Retour : `GET /api/github/callback`

Paramètres reçus de GitHub : `code`, `state`, `installation_id` (absent dans certains cas), `setup_action` (`install`, `update` ou `request`).

1. **Session.** Exiger une session Clerk. Sinon rediriger vers la connexion.
2. **`state`.** Vérifier le format, la signature (comparaison en temps constant), l'échéance, l'égalité entre `n` et le cookie `gf_install`, l'égalité entre `u` et l'utilisateur de la session. Supprimer le cookie. Tout échec → `/?github_error=state`.
3. **Rôle Clerk.** Revérifier par l'API Clerk que `u` est `org:admin` de l'organisation `o`. L'organisation active de la session n'est pas utilisée. Échec → `/?github_error=not_admin`.
4. **Demande en attente.** `setup_action=request` : l'utilisateur n'avait pas le droit d'installer et GitHub a transmis une demande au propriétaire. Rediriger vers `/?github=requested`. Rien n'est écrit.
5. **Échange du code.** `POST https://github.com/login/oauth/access_token` avec `client_id`, `client_secret`, `code`, en-tête `Accept: application/json`. Le jeton utilisateur obtenu reste en mémoire le temps de cette requête.
6. **Preuve d'accès.** `GET https://api.github.com/user` (identifiant et nom GitHub), puis `GET /user/installations` paginé. L'`installation_id` reçu doit figurer dans la liste. Sinon → `/?github_error=not_admin`. C'est ce qui empêche de présenter l'identifiant d'installation de quelqu'un d'autre.
7. **Preuve d'administration du compte GitHub.**
   - Compte de type `User` : `account.id` doit être l'identifiant de l'utilisateur.
   - Compte de type `Organization` : `GET /user/memberships/orgs/<login>` doit rendre `state = active` et `role = admin`.
   - Sinon → `/?github_error=not_admin`.
8. **Écriture**, dans une transaction :
   - créer ou mettre à jour le `workspace` de l'organisation Clerk (`slug` et `name` lus dans Clerk) ;
   - insérer l'installation. Si `installation_id` existe déjà pour un autre espace de travail → annuler, `/?github_error=already_linked`. S'il existe pour le même → mise à jour.
9. **Synchronisation.** Appeler `syncInstallation(installation_id)` (§4.3.6).
10. **Nettoyage.** Révoquer le jeton utilisateur (`DELETE /applications/<client_id>/token`), au mieux. Rediriger vers `/?connected=<account_login>`.

Erreur de GitHub à n'importe quelle étape → `/?github_error=github_unavailable`, rien n'est écrit.

**Pourquoi la preuve de l'étape 7.** Sans elle, une personne qui n'administre qu'un dépôt du compte pourrait rattacher l'installation à sa propre organisation Clerk. Chaque dépôt ajouté ensuite à l'installation par le vrai propriétaire tomberait dans cette organisation.

#### 4.3.5 Installation déjà présente : rattachement par choix

Cas : l'application est déjà installée sur le compte (par exemple après une demande approuvée plus tard par le propriétaire), donc GitHub ne renvoie pas d'`installation_id`.

1. Le retour (étapes 1 à 6) obtient la liste des installations de l'utilisateur.
2. Il garde celles qui passent la preuve de l'étape 7 et qui ne sont pas déjà rattachées.
3. Aucune → `/?github_error=none_found`.
4. Sinon, il pose un cookie `gf_claim` signé (HMAC, 10 minutes) contenant l'utilisateur, l'organisation et les identifiants d'installation autorisés, sans aucun jeton GitHub, puis redirige vers `/connect/choose`.
5. La page liste les comptes. Le choix appelle `POST /api/github/claim { "installation_id": … }`, qui vérifie le cookie, l'appartenance de l'identifiant à la liste signée, puis exécute les étapes 8 et 9.

#### 4.3.6 Synchronisation : `syncInstallation(installation_id)`

Source de vérité : GitHub, interrogé avec l'identité de l'application (jamais celle d'un utilisateur).

1. `GET /app/installations/<id>` avec le jeton d'application (§4.4). 404 → installation marquée `deleted`, ses dépôts supprimés, fin.
2. Mettre à jour `account_login`, `repository_selection`, `html_url`, `status` (`suspended` si `suspended_at` est renseigné).
3. Obtenir un jeton d'installation limité à `metadata: read`, puis `GET /installation/repositories?per_page=100` jusqu'à la dernière page.
4. Dans une transaction : créer ou mettre à jour chaque dépôt par `github_repo_id` (nom en minuscules, branche par défaut, caractère privé) ; supprimer les lignes de cette installation absentes de la liste.
5. Conflit sur le nom avec un dépôt d'une autre installation : ce dépôt est sauté et l'incident noté dans `last_sync_error`.
6. Renseigner `last_synced_at`, vider ou remplir `last_sync_error`, puis oublier les jetons en cache de cette installation.

#### 4.3.7 Webhook : `POST /api/github/webhook`

**Vérification, dans cet ordre :**

1. Lire le corps **brut** (`await request.arrayBuffer()`), 5 Mio au plus (413 au-delà). Ne rien analyser avant la vérification.
2. Lire `X-Hub-Signature-256`, de la forme `sha256=<64 caractères hexadécimaux>`. Absent ou mal formé → 401.
3. Calculer le HMAC-SHA256 du corps brut avec `GITHUB_WEBHOOK_SECRET`. Comparer avec `crypto.timingSafeEqual` sur deux tampons de même longueur. Différent → 401, corps vide.
4. Lire `X-GitHub-Delivery`. L'insérer dans `github_webhook_deliveries`. Déjà présent → 200 sans rien refaire.
5. Traiter selon `X-GitHub-Event` et `action`. Répondre 200 en moins de 10 secondes.

**Traitement :**

| Événement | Action | Effet |
|---|---|---|
| `installation` | `created` | installation inconnue : rien (elle sera rattachée par le retour). Connue : `syncInstallation` |
| `installation` | `deleted` | `status = 'deleted'`, suppression de ses dépôts, oubli des jetons |
| `installation` | `suspend` | `status = 'suspended'`, oubli des jetons |
| `installation` | `unsuspend` | `status = 'active'`, `syncInstallation` |
| `installation_repositories` | `added`, `removed` | `syncInstallation` (l'état complet est relu ; l'ordre d'arrivée des événements n'a donc pas d'importance) |
| `repository` | `renamed`, `transferred`, `deleted`, `edited` (branche par défaut) | `syncInstallation` de l'installation concernée |
| `installation_target` | `renamed` | `syncInstallation` |
| tout autre | — | 200, ignoré |

Un événement pour une installation inconnue est ignoré avec 200. Les livraisons de plus de 7 jours sont supprimées à chaque réception.

### 4.4 Jetons GitHub : `web/lib/server/github-token.ts`

**Jeton d'application** (preuve d'identité de la GitHub App, valable 10 minutes au plus) :

- Format JWT signé en RS256 avec `GITHUB_APP_PRIVATE_KEY`, par `node:crypto` (aucune bibliothèque ajoutée).
- En-tête `{ "alg": "RS256", "typ": "JWT" }`. Charge `{ "iat": maintenant − 60 s, "exp": maintenant + 540 s, "iss": "<GITHUB_APP_ID>" }`.
- `GITHUB_APP_PRIVATE_KEY` accepte la clé au format PEM, avec de vrais retours à la ligne ou des `\n` littéraux, ou la même clé encodée en base64.
- Gardé en mémoire et réutilisé jusqu'à 60 s avant son échéance.

**Jeton d'installation limité à un dépôt** :

```text
POST https://api.github.com/app/installations/<installation_id>/access_tokens
Authorization: Bearer <jeton d'application>
Accept: application/vnd.github+json
X-GitHub-Api-Version: 2022-11-28

{"repositories": ["<repo_name>"], "permissions": {"contents": "write", "metadata": "read"}}
```

- `<repo_name>` est la partie après `/` de `github_repo`.
- Réponse 201 : `{ "token": "ghs_…", "expires_at": "…" }`.
- **Cache en mémoire vive** : clé `(installation_id, github_repo_id)`, réutilisé jusqu'à 10 minutes avant `expires_at` (environ 50 minutes), 1 000 entrées au plus. Deux demandes simultanées pour la même clé partagent un seul appel.
- Jamais écrit en base, sur disque ni au journal.
- `refresh: true` dans la demande interne (§4.5) ignore et remplace l'entrée.

**Erreurs :**

| Réponse de GitHub | Effet |
|---|---|
| 404 (installation disparue), 422 (dépôt hors de l'installation) | la demande interne répond 403 `forbidden` ; `syncInstallation` est lancé |
| 401 (jeton d'application refusé : clé ou horloge) | 503 `unavailable` + ligne d'erreur |
| 403 (installation suspendue) | 403 `forbidden`, `status = 'suspended'` |
| 5xx, délai dépassé (5 s) | 503 `unavailable` |

### 4.5 Interface interne `POST /api/internal/repo-token`

Appelée par la passerelle après l'identification. Interface commune aux lots B et C.

**Demande :**

```text
POST <GITFACET_CONTROL_URL>/api/internal/repo-token
Authorization: Bearer <INTERNAL_API_SECRET>
Content-Type: application/json

{"user_id": "user_2abcDEF", "repo": "acme/company-brain", "refresh": false}
```

| Champ | Règle |
|---|---|
| `user_id` | `external_subject` de l'identité ; `^user_[A-Za-z0-9]+$` |
| `repo` | `owner/repo` en minuscules ; `^[a-z0-9_.-]+/[a-z0-9_.-]+$` |
| `refresh` | facultatif, défaut `false` ; `true` force un jeton neuf |

**Réponses**, toutes avec `Cache-Control: no-store` :

| Code | Corps | Sens |
|---|---|---|
| 200 | `{"workspace_id":"<uuid>","workspace_slug":"acme","repo":"acme/company-brain","branch":"main","token":"ghs_…","expires_at":"2026-12-09T15:04:05Z"}` | accès accordé |
| 400 | `{"error":"invalid_request","detail":"…"}` | demande mal formée |
| 401 | `{"error":"unauthorized"}` | secret absent ou faux |
| 403 | `{"error":"forbidden"}` | dépôt inconnu, désactivé, installation suspendue, ou utilisateur non membre : **même réponse** |
| 503 | `{"error":"unavailable"}` | Postgres, Clerk ou GitHub injoignable |

- `branch` et `expires_at` sont deux champs nouveaux. `token` et `expires_at` peuvent valoir `null` (dépôt sans installation), cas que la version 1 ne produit pas.
- La passerelle transforme `token` en en-tête `Basic` avec l'utilisateur `x-access-token`.

**Traitement côté `web`, à coût constant** (pour qu'on ne puisse pas distinguer « inconnu » de « non membre » par le temps de réponse) :

1. Vérifier le secret en temps constant. Refuser aussi toute requête qui porte `X-Forwarded-For` : les appels par le réseau privé n'en ont pas, ceux qui passent par l'entrée publique de Railway en ont un. Cette seconde vérification est une protection supplémentaire, le secret reste le contrôle principal (point à vérifier V3).
2. Valider `user_id` et `repo`.
3. **Toujours** demander à Clerk la liste des organisations de l'utilisateur (`users.getOrganizationMembershipList`).
4. **Toujours** exécuter une seule requête SQL : le dépôt `enabled`, d'une installation `active`, dont l'espace de travail appartient à l'une de ces organisations.
5. Aucune ligne → 403. Une ligne → jeton (§4.4) → 200.

`RepoTokenDeps` devient `{ listUserOrgIds(userId), findRepoForOrgs(repo, orgIds), getRepoToken(row, { refresh }) }`. Les tests de `lib/repo-token.test.ts` sont adaptés.

### 4.6 Interface web

**Pages :**

| Page | Contenu |
|---|---|
| `/` sans organisation active | sélecteur d'organisation Clerk (inchangé) |
| `/` avec organisation | tableau de bord des dépôts (ci-dessous) |
| `/repos/[owner]/[repo]` | commandes à copier, puis explorateur des droits du dépôt |
| `/connect/choose` | choix du compte GitHub à rattacher (§4.3.5) |
| `/git-token` | **supprimée**, avec son lien d'en-tête, son en-tête dans `next.config.ts` et la variable `CLERK_GIT_JWT_TEMPLATE`. `gfct` la remplace |

**Tableau de bord `/` :**

1. Titre : nom de l'organisation Clerk.
2. Bouton principal **« Connecter des dépôts GitHub »**, visible par les administrateurs, vers `/api/github/install`.
3. Un bloc par installation : nom et type du compte GitHub, état (`Active`, `Suspendue`), « Synchronisé il y a … » ou l'erreur de synchronisation, bouton « Synchroniser », lien « Gérer sur GitHub » (`html_url`), action « Détacher » avec confirmation.
4. Sous chaque installation, ses dépôts : nom, privé ou public, branche servie, interrupteur « Exposé par GitFacet » (administrateurs), lien vers la page du dépôt.
5. État vide : une phrase d'explication et le bouton principal.
6. Bandeau de retour selon `?connected=`, `?github=requested` ou `?github_error=` : un message en français par code (`state`, `not_admin`, `already_linked`, `none_found`, `github_unavailable`).
7. Un membre non administrateur voit la liste et les commandes, sans aucune action de modification.

**Commandes à copier**, sur chaque dépôt exposé, avec un bouton de copie par ligne :

```text
gfct auth login --url https://git.gitfacet.com/<owner>/<repo>.git
git clone https://git.gitfacet.com/<owner>/<repo>.git
```

L'origine vient de `GITACL_PUBLIC_URL`.

**Explorateur des droits.** `web/lib/github.ts` ne vise plus le dépôt de démonstration en dur ni `GITHUB_TOKEN` : il reçoit le dépôt, la branche et un jeton d'installation en lecture seule (`contents: read`). `app/explorer.tsx` est réutilisé tel quel sur `/repos/[owner]/[repo]`.

**Qualité attendue :** composants existants (shadcn, Tailwind 4), textes en français, mise en page lisible sur téléphone, états de chargement et d'erreur pour chaque action, aucun secret envoyé au navigateur.

`web/AGENTS.md` s'applique : cette version de Next.js diffère des habitudes, lire `node_modules/next/dist/docs/` avant d'écrire.

### 4.7 `web/Dockerfile` de production

| Étape | Contenu |
|---|---|
| Dépendances | image Node 24 Alpine épinglée par empreinte, `npm ci` |
| Construction | `next build` avec `output: "standalone"` dans `next.config.ts` ; `ARG NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` (cette valeur est figée dans le code envoyé au navigateur) |
| Exécution | même image de base ; copie de `.next/standalone`, `.next/static`, `public/` et `db/` ; `USER node` ; `ENV NODE_ENV=production HOSTNAME=:: PORT=3000` |
| Commande | `node db/migrate.mjs && exec node server.js` (la migration est sautée si `GITFACET_MIGRATE_ON_START=0`) |

- Contexte de construction : `web/`, avec son propre `.dockerignore`.
- `web/vercel.json` est supprimé. `web/railway.toml` déclare le Dockerfile et le contrôle de santé `/api/health`.
- Les pages authentifiées sont rendues à la demande : la construction n'a besoin d'aucun secret.

### 4.8 Variables d'environnement de `web`

| Variable | Rôle |
|---|---|
| `DATABASE_URL` | Postgres Railway |
| `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `CLERK_SECRET_KEY` | Clerk |
| `NEXT_PUBLIC_CLERK_SIGN_IN_URL`, `NEXT_PUBLIC_CLERK_SIGN_UP_URL` | pages de connexion (inchangées) |
| `INTERNAL_API_SECRET` | secret partagé avec la passerelle, 32 caractères au moins |
| `APP_URL` | origine publique de `web` (`https://gitfacet.com`) |
| `GITACL_PUBLIC_URL` | origine publique de la passerelle (`https://git.gitfacet.com`) |
| `GITHUB_APP_ID`, `GITHUB_APP_SLUG` | identifiant et nom court de la GitHub App |
| `GITHUB_APP_CLIENT_ID`, `GITHUB_APP_CLIENT_SECRET` | échange du code d'autorisation |
| `GITHUB_APP_PRIVATE_KEY` | clé privée de l'application |
| `GITHUB_WEBHOOK_SECRET` | signature des webhooks |
| `GITHUB_STATE_SECRET` | signature du `state` et du cookie de choix, 32 octets au moins |
| `GITHUB_API_URL`, `GITHUB_WEB_URL` | défauts `https://api.github.com` et `https://github.com` ; changés dans les tests |
| `GITFACET_MIGRATE_ON_START` | défaut `1` |

Supprimées : `CLERK_GIT_JWT_TEMPLATE`, `GITHUB_TOKEN`. Une variable obligatoire absente arrête la route concernée avec 503 et une ligne d'erreur, jamais avec un secret dans le message.

### 4.9 Tests de `web`

- Lanceur : `node --test` sur les fichiers `*.test.ts` (Node 24 lit TypeScript directement). Script `npm test` ajouté à `package.json`.
- Aucun appel réseau réel : GitHub, Clerk et Postgres sont remplacés par des dépendances injectées.
- Cas obligatoires : listés dans les critères du lot C.

---

## 5. Écarts de spécification à écrire

Chaque lot rédige ses écarts dans son propre dossier `openspec/changes/…` ; la fusion dans `openspec/specs/` se fait à l'archivage.

| Spécification | Exigence | Écart | Lot |
|---|---|---|---|
| `controle-push` | « Refus du dépôt amont » : explication fixe unique | quatre explications fixes selon la cause (§2.8) | A |
| `identite` | interface de la brique | identité à deux champs, `OIDC_USER_CLAIM`, identification avant résolution du dépôt | A |
| `image-deployable` | entretien du dépôt interne de josh | seuils 20 et 28, exclusion des pushs seulement, cas du josh externe (§2.7) | A |
| `image-deployable` | « Aucun état durable » | reste vraie pour l'image OSS ; l'image SaaS a un volume et `web` a Postgres | B |
| nouvelle : `pool-josh` | — | §3.2 | B |
| nouvelle : `locataires-saas` | — | §3.1, §3.3, table des réponses du §2.4 | B |
| nouvelle : `plan-de-controle-web` | — | §4 | C |

---

## 6. Points ouverts et vérifications sur pièces

**Décisions qui reviennent à Antoine** (un choix par défaut est retenu pour ne pas bloquer) :

| N° | Question | Choix par défaut |
|---|---|---|
| O1 | Identifiant des personnes en SaaS : partie avant `@` de l'adresse, ou nom d'utilisateur Clerk ? | Adresse (`OIDC_USER_CLAIM=email`), compatible avec les fichiers de droits actuels |
| O2 | Qui peut connecter des dépôts : administrateurs de l'organisation Clerk seulement, ou tout membre ? | Administrateurs seulement |
| O3 | Les modules SaaS (`tenant-saas`, `josh-pool`, `crates/saas`) sont-ils livrés dans le dossier distribuable `dist/release/` ? | Oui : le fichier de verrouillage des dépendances est commun |
| O4 | Faut-il isoler les ports de josh des autres services du projet Railway ? | Non en version 1 ; risque noté au §3.2 |
| O5 | Après désinstallation de la GitHub App, faut-il effacer tout de suite le cache de josh de ces dépôts ? | Non : il n'est plus atteignable et disparaît au nettoyage du disque |

**Faits à vérifier avec la vraie GitHub App de préproduction et Railway** (lots B et C) :

| N° | Fait supposé | Si faux |
|---|---|---|
| V1 | `GET /user/memberships/orgs/<login>` répond avec le jeton utilisateur de l'application | ajouter la permission d'organisation `Members : lecture` à la GitHub App, sans changer le code |
| V2 | Avec l'autorisation pendant l'installation, GitHub renvoie bien `code`, `state` et `installation_id` vers l'adresse de retour | le parcours du §4.3.5 (rattachement par choix) couvre le cas |
| V3 | L'entrée publique de Railway ajoute toujours `X-Forwarded-For`, et les appels du réseau privé jamais | retirer cette vérification secondaire ; le secret partagé suffit |
| V4 | L'image `joshproject/josh-proxy` contient un outil pour abandonner les droits `root` | l'installer dans `dist/Dockerfile.saas` |
| V5 | Le dépôt miroir de josh ne dépasse pas 20 paquets pendant le test d'endurance | le signaler ; ne pas inventer de commande de regroupement non vérifiée |
