//! Brique d'identité : « qui a fait cette requête ? », à partir du jeton reçu de `git`.
//!
//! Deux fournisseurs (capacité `identite`, openspec/changes/mvp-phase-1) :
//! - `oidc` : le mot de passe HTTP Basic est un jeton d'identité OpenID Connect (JWT RS256)
//!   signé par l'émetteur configuré. Fonctionne avec Clerk (jeton de « JWT template »)
//!   comme avec Google Workspace : découverte, clés publiques (JWKS), signature,
//!   `iss`, `aud`, dates, email vérifié, domaine de l'organisation.
//! - `dev` : le nom d'utilisateur HTTP Basic est l'identité, sans vérification.
//!
//! La brique rend une identité, un refus (401) ou « indisponible » (503) ; elle ne décide
//! d'aucun droit.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};

pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";
/// Tolérance d'horloge (60 s) et durée de vie maximale par défaut d'un jeton (24 h ; Clerk
/// OAuth émet des jetons d'identité de 86 400 s, réglable via `OIDC_MAX_LIFETIME_SECS`).
const CLOCK_SKEW: i64 = 60;
pub const DEFAULT_MAX_LIFETIME: i64 = 86_400;
/// Délai minimal entre deux rechargements des clés déclenchés par un `kid` inconnu.
const JWKS_COOLDOWN: Duration = Duration::from_secs(30);
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Personne de l'organisation, identifiant conforme à `^[a-z0-9][a-z0-9._-]*$`.
    Person(String),
    /// Jeton refusé → HTTP 401. Le motif va au journal, jamais au client.
    Refused(String),
    /// Un service dont dépend la brique ne répond pas → HTTP 503, sans repli.
    Unavailable(String),
}

#[derive(Debug, Clone)]
pub struct OidcConfig {
    /// Émetteur, en https, sans `/` final. Clerk : URL de la Frontend API
    /// (ex. `https://clerk.acme.test` ou `https://xxx.clerk.accounts.dev`).
    pub issuer: String,
    /// Valeurs admises pour `aud` (le jeton doit en porter une seule).
    pub audiences: Vec<String>,
    /// Domaine de l'organisation : l'email doit être `<identifiant>@<ORG_DOMAIN>`. Obligatoire
    /// avec Google. Absent (autre émetteur) : tout email vérifié est accepté, l'identité est la
    /// partie avant `@` (l'émetteur choisit qui peut se connecter, ex. une organisation Clerk).
    pub org_domain: Option<String>,
    /// Clerk : si défini, le champ `org_id` du jeton doit valoir cette organisation.
    pub org_id: Option<String>,
    /// Client OAuth public de la CLI `gfct` (PKCE, redirection sur 127.0.0.1), annoncé par
    /// `/.well-known/oauth-protected-resource`. Ajouté à `audiences` s'il n'y figure pas.
    pub cli_client_id: Option<String>,
    /// Secret du client de la CLI, seulement pour un client « application de bureau »
    /// dont le secret n'est pas confidentiel (Google). Publié tel quel aux clients.
    pub cli_client_secret: Option<String>,
    /// Durée de vie maximale (`exp - iat`) acceptée pour un jeton d'identité, en secondes.
    pub max_lifetime: i64,
}

#[derive(Debug, Clone)]
pub enum ProviderConfig {
    Dev,
    Oidc(OidcConfig),
}

const OIDC_VARS: &[&str] = &[
    "OIDC_ISSUER",
    "OIDC_AUDIENCES",
    "OIDC_ORG_ID",
    "OIDC_CLI_CLIENT_ID",
    "OIDC_CLI_CLIENT_SECRET",
    "OIDC_MAX_LIFETIME_SECS",
    "ORG_DOMAIN",
];

impl ProviderConfig {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var_nonempty = |name: &str| get(name).filter(|v| !v.is_empty());
        match get("IDENTITY_PROVIDER").as_deref() {
            None | Some("oidc") => Ok(ProviderConfig::Oidc(OidcConfig::from_lookup(var_nonempty)?)),
            Some("dev") => {
                let set: Vec<&str> = OIDC_VARS
                    .iter()
                    .copied()
                    .filter(|v| var_nonempty(v).is_some())
                    .collect();
                if !set.is_empty() {
                    bail!(
                        "configuration invalide : variables OIDC_* interdites avec IDENTITY_PROVIDER=dev : {}",
                        set.join(", ")
                    );
                }
                Ok(ProviderConfig::Dev)
            }
            Some(_) => bail!("configuration invalide : IDENTITY_PROVIDER doit valoir oidc ou dev"),
        }
    }
}

impl OidcConfig {
    /// Lecture de la configuration ; `var` rend `None` pour une variable absente ou vide.
    pub fn from_lookup(var: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let issuer = var("OIDC_ISSUER")
            .context("configuration invalide : OIDC_ISSUER est obligatoire")?
            .trim_end_matches('/')
            .to_string();
        if !issuer.starts_with("https://") {
            bail!("configuration invalide : OIDC_ISSUER doit être en https : {issuer}");
        }
        let mut audiences: Vec<String> = var("OIDC_AUDIENCES")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let cli_client_id = var("OIDC_CLI_CLIENT_ID").map(|v| v.trim().to_string());
        if let Some(id) = &cli_client_id {
            // Le jeton obtenu par la CLI porte son propre client comme destinataire.
            if !audiences.contains(id) {
                audiences.push(id.clone());
            }
        }
        if audiences.is_empty() {
            bail!("configuration invalide : OIDC_AUDIENCES ou OIDC_CLI_CLIENT_ID est obligatoire");
        }
        let org_domain = var("ORG_DOMAIN")
            .map(|d| d.trim().to_lowercase())
            .filter(|d| !d.is_empty());
        if org_domain.is_none() {
            if issuer == GOOGLE_ISSUER {
                bail!("configuration invalide : ORG_DOMAIN est obligatoire avec Google");
            }
            tracing::warn!(
                %issuer,
                "ORG_DOMAIN absent : tout email vérifié par l'émetteur est accepté (identité = partie avant @)"
            );
        }
        let cli_client_secret = var("OIDC_CLI_CLIENT_SECRET");
        if cli_client_secret.is_some() && cli_client_id.is_none() {
            bail!("configuration invalide : OIDC_CLI_CLIENT_SECRET sans OIDC_CLI_CLIENT_ID");
        }
        let max_lifetime = match var("OIDC_MAX_LIFETIME_SECS") {
            None => DEFAULT_MAX_LIFETIME,
            Some(v) => match v.trim().parse::<i64>() {
                Ok(n) if n > 0 => n,
                _ => bail!("configuration invalide : OIDC_MAX_LIFETIME_SECS invalide : {v:?}"),
            },
        };
        Ok(OidcConfig {
            issuer,
            audiences,
            org_domain,
            org_id: var("OIDC_ORG_ID"),
            cli_client_id,
            cli_client_secret,
            max_lifetime,
        })
    }
}

/// Champs lus dans le jeton. `aud` : chaîne ou tableau ; `email_verified` : booléen ou chaîne.
#[derive(Debug, Deserialize)]
pub struct Claims {
    pub aud: serde_json::Value,
    pub iat: i64,
    pub exp: i64,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub email_verified: Option<serde_json::Value>,
    #[serde(default)]
    pub hd: Option<String>,
    #[serde(default)]
    pub org_id: Option<String>,
}

pub fn is_person_id(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(x) if x.is_ascii_lowercase() || x.is_ascii_digit())
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || matches!(x, '.' | '_' | '-'))
        && !s.starts_with("agent-")
}

/// Contrôles sur le contenu d'un jeton dont la signature et `iss` sont déjà vérifiés.
pub fn check_claims(cfg: &OidcConfig, c: &Claims, now: i64) -> Result<String, String> {
    // Destinataire unique, parmi ceux attendus (contrôle 7).
    let aud = match &c.aud {
        serde_json::Value::String(s) => s.as_str(),
        serde_json::Value::Array(a) if a.len() == 1 => a[0].as_str().unwrap_or(""),
        _ => return Err("aud : destinataire absent ou multiple".into()),
    };
    if !cfg.audiences.iter().any(|a| a == aud) {
        return Err(format!("aud : destinataire étranger {aud:?}"));
    }
    // Dates (contrôles 8 à 10).
    if c.exp + CLOCK_SKEW < now {
        return Err("exp : jeton expiré".into());
    }
    if c.iat > now + CLOCK_SKEW {
        return Err("iat : émis dans le futur".into());
    }
    if c.exp - c.iat > cfg.max_lifetime {
        return Err(format!(
            "durée de vie {}s > {}s",
            c.exp - c.iat,
            cfg.max_lifetime
        ));
    }
    // Organisation Clerk (facultatif).
    if let Some(want) = &cfg.org_id {
        if c.org_id.as_deref() != Some(want.as_str()) {
            return Err(format!("org_id : {:?}, attendu {want}", c.org_id));
        }
    }
    // Email présent et vérifié (contrôles 12, 13).
    let email = c
        .email
        .as_deref()
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .ok_or("email absent")?;
    match &c.email_verified {
        Some(serde_json::Value::Bool(true)) => {}
        Some(serde_json::Value::String(s)) if s == "true" => {}
        _ => return Err("email_verified : email non vérifié".into()),
    }
    // Domaine : Google signe `hd` pour un compte Workspace ; Clerk n'en a pas, l'email
    // vérifié suffit. S'il est présent, `hd` doit valoir le domaine (contrôle 15).
    match (&c.hd, &cfg.org_domain) {
        (Some(hd), Some(want)) if hd.to_lowercase() != *want => return Err(format!("hd={hd}")),
        (None, _) if cfg.issuer == GOOGLE_ISSUER => {
            return Err("hd absent (compte hors Workspace)".into())
        }
        _ => {}
    }
    let (local, domain) = email.split_once('@').ok_or("email sans @")?;
    if domain.is_empty() {
        return Err("email sans domaine".into());
    }
    if let Some(want) = &cfg.org_domain {
        if domain != want {
            return Err(format!("email hors du domaine {want} : {domain}"));
        }
    }
    if !is_person_id(local) {
        return Err(format!("identifiant invalide : {local:?}"));
    }
    Ok(local.to_string())
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
}

struct Keys {
    jwks_uri: Option<String>,
    by_kid: HashMap<String, DecodingKey>,
    last_refresh: Option<Instant>,
}

pub struct Oidc {
    cfg: OidcConfig,
    http: reqwest::Client,
    keys: RwLock<Keys>,
    refresh: Mutex<()>,
}

pub enum Provider {
    Dev,
    Oidc(Box<Oidc>),
}

impl Provider {
    pub async fn new(cfg: ProviderConfig) -> Result<Self> {
        match cfg {
            ProviderConfig::Dev => Ok(Provider::Dev),
            ProviderConfig::Oidc(cfg) => {
                let oidc = Oidc::new(cfg)?;
                // Émetteur injoignable au démarrage : on réessaiera à la première requête
                // (réponse « indisponible » d'ici là). Émetteur incohérent : arrêt.
                if let Err(e) = oidc.refresh_keys().await {
                    match e {
                        Fetch::Network(e) => {
                            tracing::warn!("émetteur OIDC injoignable au démarrage : {e:#}")
                        }
                        Fetch::Config(e) => return Err(e),
                    }
                }
                Ok(Provider::Oidc(Box::new(oidc)))
            }
        }
    }

    /// Configuration OIDC, absente avec `dev`.
    pub fn oidc_config(&self) -> Option<&OidcConfig> {
        match self {
            Provider::Dev => None,
            Provider::Oidc(o) => Some(&o.cfg),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Provider::Dev => "dev",
            Provider::Oidc(_) => "oidc",
        }
    }

    /// Prêt à trancher (`/ready`) : en `oidc`, clés de l'émetteur chargées au moins une fois
    /// (nouvel essai à chaque appel tant qu'elles ne le sont pas).
    pub async fn is_ready(&self) -> bool {
        match self {
            Provider::Dev => true,
            Provider::Oidc(o) => o.ready().await,
        }
    }

    /// `user` et `password` viennent de `Authorization: Basic`.
    pub async fn identify(&self, user: &str, password: &str) -> Verdict {
        match self {
            Provider::Dev => {
                if is_person_id(user) {
                    Verdict::Person(user.to_string())
                } else {
                    Verdict::Refused(format!("identifiant invalide : {user:?}"))
                }
            }
            Provider::Oidc(o) => o.verify(password.trim()).await,
        }
    }
}

enum Fetch {
    Network(anyhow::Error),
    Config(anyhow::Error),
}

impl Oidc {
    pub fn new(cfg: OidcConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .https_only(true)
            .build()?;
        Ok(Oidc {
            cfg,
            http,
            keys: RwLock::new(Keys {
                jwks_uri: None,
                by_kid: HashMap::new(),
                last_refresh: None,
            }),
            refresh: Mutex::new(()),
        })
    }

    async fn ready(&self) -> bool {
        if self.keys.read().await.last_refresh.is_some() {
            return true;
        }
        let _guard = self.refresh.lock().await;
        self.keys.read().await.last_refresh.is_some() || self.refresh_keys().await.is_ok()
    }

    async fn refresh_keys(&self) -> Result<(), Fetch> {
        let jwks_uri = self.keys.read().await.jwks_uri.clone();
        let jwks_uri = match jwks_uri {
            Some(u) => u,
            None => {
                let url = format!("{}/.well-known/openid-configuration", self.cfg.issuer);
                let d: Discovery = self
                    .get_json(&url)
                    .await
                    .map_err(|e| Fetch::Network(e.context(format!("découverte {url}"))))?;
                if d.issuer.trim_end_matches('/') != self.cfg.issuer {
                    return Err(Fetch::Config(anyhow::anyhow!(
                        "configuration invalide : OIDC_ISSUER {} mais la découverte annonce {}",
                        self.cfg.issuer,
                        d.issuer
                    )));
                }
                if !d.jwks_uri.starts_with("https://") {
                    return Err(Fetch::Config(anyhow::anyhow!(
                        "configuration invalide : jwks_uri doit être en https : {}",
                        d.jwks_uri
                    )));
                }
                d.jwks_uri
            }
        };
        let set: JwkSet = self
            .get_json(&jwks_uri)
            .await
            .map_err(|e| Fetch::Network(e.context(format!("clés {jwks_uri}"))))?;
        let mut by_kid = HashMap::new();
        for jwk in &set.keys {
            let (Some(kid), Ok(key)) = (&jwk.common.key_id, DecodingKey::from_jwk(jwk)) else {
                continue;
            };
            by_kid.insert(kid.clone(), key);
        }
        let mut k = self.keys.write().await;
        k.jwks_uri = Some(jwks_uri);
        k.by_kid = by_kid;
        k.last_refresh = Some(Instant::now());
        Ok(())
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        Ok(self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    async fn key_for(&self, kid: &str) -> Result<Option<DecodingKey>, String> {
        if let Some(k) = self.keys.read().await.by_kid.get(kid) {
            return Ok(Some(k.clone()));
        }
        // `kid` inconnu : rotation possible chez l'émetteur, on recharge (une seule fois
        // à la fois, et pas plus d'une fois par JWKS_COOLDOWN).
        let _guard = self.refresh.lock().await;
        {
            let k = self.keys.read().await;
            if let Some(key) = k.by_kid.get(kid) {
                return Ok(Some(key.clone()));
            }
            if k.jwks_uri.is_some() && k.last_refresh.is_some_and(|t| t.elapsed() < JWKS_COOLDOWN) {
                // Rechargement trop récent pour trancher : la clé peut venir d'une rotation.
                // « Indisponible » (503) et non refus (401), sinon git efface un jeton valide.
                return Err(format!(
                    "clé {kid:?} inconnue, clés rechargées il y a moins de {JWKS_COOLDOWN:?}"
                ));
            }
        }
        match self.refresh_keys().await {
            Ok(()) => Ok(self.keys.read().await.by_kid.get(kid).cloned()),
            Err(Fetch::Network(e)) | Err(Fetch::Config(e)) => Err(format!("{e:#}")),
        }
    }

    pub async fn verify(&self, token: &str) -> Verdict {
        let header = match jsonwebtoken::decode_header(token) {
            Ok(h) => h,
            Err(e) => return Verdict::Refused(format!("format : {e}")),
        };
        if header.alg != Algorithm::RS256 {
            return Verdict::Refused(format!("alg {:?} refusé", header.alg));
        }
        let Some(kid) = header.kid else {
            return Verdict::Refused("kid absent".into());
        };
        let key = match self.key_for(&kid).await {
            Ok(Some(k)) => k,
            Ok(None) => return Verdict::Refused(format!("clé inconnue : {kid}")),
            Err(e) => return Verdict::Unavailable(e),
        };
        verify_with_key(&self.cfg, token, &key, now())
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Signature RS256, `iss`, puis [`check_claims`].
pub fn verify_with_key(cfg: &OidcConfig, token: &str, key: &DecodingKey, now: i64) -> Verdict {
    let mut v = Validation::new(Algorithm::RS256);
    let mut issuers = vec![cfg.issuer.clone()];
    if cfg.issuer == GOOGLE_ISSUER {
        issuers.push("accounts.google.com".into());
    }
    v.set_issuer(&issuers);
    v.set_required_spec_claims(&["iss", "aud", "sub", "exp", "iat"]);
    // Dates et destinataire : vérifiés par check_claims avec nos propres règles.
    v.validate_exp = false;
    v.validate_aud = false;
    v.validate_nbf = false;
    let claims = match jsonwebtoken::decode::<Claims>(token, key, &v) {
        Ok(d) => d.claims,
        Err(e) => return Verdict::Refused(format!("jeton invalide : {e}")),
    };
    match check_claims(cfg, &claims, now) {
        Ok(id) => Verdict::Person(id),
        Err(why) => Verdict::Refused(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{encode, EncodingKey, Header};
    use serde_json::json;

    const ISS: &str = "https://clerk.acme.test";
    const T0: i64 = 1_800_000_000;

    fn cfg() -> OidcConfig {
        OidcConfig {
            issuer: ISS.into(),
            audiences: vec!["https://git.acme.test".into()],
            org_domain: Some("acme.test".into()),
            org_id: None,
            cli_client_id: None,
            cli_client_secret: None,
            max_lifetime: DEFAULT_MAX_LIFETIME,
        }
    }

    fn base() -> serde_json::Value {
        json!({
            "iss": ISS, "sub": "user_2abc", "aud": "https://git.acme.test",
            "iat": T0, "exp": T0 + 3600, "nbf": T0,
            "email": "Alice@acme.test", "email_verified": true,
            "org_id": "org_1",
        })
    }

    fn sign(claims: &serde_json::Value, pem: &[u8], alg: Algorithm) -> String {
        let mut h = Header::new(alg);
        h.kid = Some("k1".into());
        let key = match alg {
            Algorithm::HS256 => EncodingKey::from_secret(pem),
            _ => EncodingKey::from_rsa_pem(pem).unwrap(),
        };
        encode(&h, claims, &key).unwrap()
    }

    const PRIV: &[u8] = include_bytes!("../tests/fixtures/test-rsa.pem");
    const PUB: &[u8] = include_bytes!("../tests/fixtures/test-rsa.pub.pem");
    const OTHER: &[u8] = include_bytes!("../tests/fixtures/other-rsa.pem");

    fn check(claims: serde_json::Value) -> Verdict {
        check_with(&cfg(), claims)
    }
    fn check_with(cfg: &OidcConfig, claims: serde_json::Value) -> Verdict {
        let t = sign(&claims, PRIV, Algorithm::RS256);
        verify_with_key(cfg, &t, &DecodingKey::from_rsa_pem(PUB).unwrap(), T0 + 10)
    }
    fn with(k: &str, v: serde_json::Value) -> serde_json::Value {
        let mut c = base();
        c[k] = v;
        c
    }
    fn without(k: &str) -> serde_json::Value {
        let mut c = base();
        c.as_object_mut().unwrap().remove(k);
        c
    }
    fn refused(v: Verdict) -> bool {
        matches!(v, Verdict::Refused(_))
    }

    #[test]
    fn clerk_token_accepted() {
        assert_eq!(check(base()), Verdict::Person("alice".into()));
        assert_eq!(
            check(with("email_verified", json!("true"))),
            Verdict::Person("alice".into())
        );
        assert_eq!(
            check(with("aud", json!(["https://git.acme.test"]))),
            Verdict::Person("alice".into())
        );
    }

    #[test]
    fn bad_signature_or_alg() {
        let key = DecodingKey::from_rsa_pem(PUB).unwrap();
        let other = sign(&base(), OTHER, Algorithm::RS256);
        assert!(refused(verify_with_key(&cfg(), &other, &key, T0)));
        let hs = sign(&base(), PUB, Algorithm::HS256);
        assert!(refused(verify_with_key(&cfg(), &hs, &key, T0)));
        let mut t = sign(&base(), PRIV, Algorithm::RS256);
        t.push('x');
        assert!(refused(verify_with_key(&cfg(), &t, &key, T0)));
    }

    #[test]
    fn claims_refused() {
        assert!(refused(check(with("iss", json!("https://evil.example")))));
        assert!(refused(check(with("aud", json!("autre-appli")))));
        assert!(refused(check(with(
            "aud",
            json!(["https://git.acme.test", "autre"])
        ))));
        assert!(refused(check(with("exp", json!(T0 - 100)))));
        assert!(refused(check(with("iat", json!(T0 + 3600)))));
        assert!(refused(check(with("exp", json!(T0 + 30 * 86400)))));
        assert!(refused(check(without("email"))));
        assert!(refused(check(without("email_verified"))));
        assert!(refused(check(with("email_verified", json!(false)))));
        assert!(refused(check(with("email", json!("alice@acme-labs.test")))));
        assert!(refused(check(with(
            "email",
            json!("agent-brain@acme.test")
        ))));
        assert!(refused(check(with("email", json!("élodie@acme.test")))));
        assert!(refused(check(with("hd", json!("evil.test")))));
        assert!(refused(check(without("sub"))));
    }

    #[test]
    fn clerk_org_required() {
        let mut c = cfg();
        c.org_id = Some("org_1".into());
        assert_eq!(check_with(&c, base()), Verdict::Person("alice".into()));
        assert!(refused(check_with(&c, with("org_id", json!("org_2")))));
        assert!(refused(check_with(&c, without("org_id"))));
    }

    fn lookup(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| {
            vars.iter()
                .find(|(k, v)| k == name && !v.is_empty())
                .map(|(_, v)| v.clone())
        }
    }

    #[test]
    fn cli_client_is_added_to_audiences() {
        let c = OidcConfig::from_lookup(lookup(&[
            ("OIDC_ISSUER", ISS),
            ("OIDC_AUDIENCES", "https://git.acme.test"),
            ("OIDC_CLI_CLIENT_ID", "cli-123"),
            ("ORG_DOMAIN", "Acme.Test"),
        ]))
        .unwrap();
        assert_eq!(c.audiences, vec!["https://git.acme.test", "cli-123"]);
        assert_eq!(c.org_domain.as_deref(), Some("acme.test"));
        // Le client de la CLI seul suffit.
        let c = OidcConfig::from_lookup(lookup(&[
            ("OIDC_ISSUER", ISS),
            ("OIDC_CLI_CLIENT_ID", "cli-123"),
        ]))
        .unwrap();
        assert_eq!(c.audiences, vec!["cli-123"]);
        assert!(OidcConfig::from_lookup(lookup(&[("OIDC_ISSUER", ISS)])).is_err());
    }

    #[test]
    fn org_domain_mandatory_only_with_google() {
        assert!(OidcConfig::from_lookup(lookup(&[
            ("OIDC_ISSUER", GOOGLE_ISSUER),
            ("OIDC_CLI_CLIENT_ID", "cli.apps.googleusercontent.com"),
        ]))
        .is_err());
        let c = OidcConfig::from_lookup(lookup(&[
            ("OIDC_ISSUER", ISS),
            ("OIDC_AUDIENCES", "https://git.acme.test"),
        ]))
        .unwrap();
        assert_eq!(c.org_domain, None);
    }

    #[test]
    fn without_org_domain_any_verified_email_gives_its_local_part() {
        let mut c = cfg();
        c.org_domain = None;
        assert_eq!(
            check_with(&c, with("email", json!("Alice@ailleurs.test"))),
            Verdict::Person("alice".into())
        );
        assert!(refused(check_with(
            &c,
            with("email_verified", json!(false))
        )));
        assert!(refused(check_with(
            &c,
            with("email", json!("agent-x@acme.test"))
        )));
        assert!(refused(check_with(&c, with("email", json!("alice@")))));
        // Avec ORG_DOMAIN : contrôle strict.
        assert!(refused(check(with("email", json!("alice@ailleurs.test")))));
    }

    #[test]
    fn google_requires_hd() {
        let mut c = cfg();
        c.issuer = GOOGLE_ISSUER.into();
        let g = with("iss", json!("accounts.google.com"));
        assert!(refused(check_with(&c, g.clone())));
        let mut ok = g;
        ok["hd"] = json!("acme.test");
        assert_eq!(check_with(&c, ok), Verdict::Person("alice".into()));
    }

    /// Oidc dont les clés ont été chargées à l'instant (`k1` = clé de test) ; émetteur injoignable.
    fn loaded() -> Oidc {
        let mut c = cfg();
        c.issuer = "https://127.0.0.1:1".into();
        let o = Oidc::new(c).unwrap();
        {
            let mut k = o.keys.try_write().unwrap();
            k.jwks_uri = Some("https://127.0.0.1:1/jwks".into());
            k.by_kid
                .insert("k1".into(), DecodingKey::from_rsa_pem(PUB).unwrap());
            k.last_refresh = Some(Instant::now());
        }
        o
    }

    #[tokio::test]
    async fn unknown_kid_during_cooldown_is_unavailable() {
        let o = loaded();
        let mut h = Header::new(Algorithm::RS256);
        h.kid = Some("k2".into());
        let t = encode(&h, &base(), &EncodingKey::from_rsa_pem(OTHER).unwrap()).unwrap();
        // Clés rechargées à l'instant : k2 peut venir d'une rotation, on ne peut pas trancher.
        assert!(matches!(o.verify(&t).await, Verdict::Unavailable(_)));
        // Clé connue : jugée normalement (ici refus de date, pas « indisponible »).
        let known = sign(&base(), PRIV, Algorithm::RS256);
        assert!(refused(o.verify(&known).await));
    }

    #[tokio::test]
    async fn ready_only_once_keys_are_loaded() {
        assert!(loaded().ready().await);
        let mut c = cfg();
        c.issuer = "https://127.0.0.1:1".into();
        assert!(!Oidc::new(c).unwrap().ready().await);
    }

    #[test]
    fn person_ids() {
        assert!(is_person_id("alice"));
        assert!(is_person_id("j.dupont-2"));
        assert!(!is_person_id("Alice"));
        assert!(!is_person_id("agent-brain"));
        assert!(!is_person_id(".x"));
        assert!(!is_person_id(""));
    }

    #[test]
    fn max_lifetime_default_and_override() {
        // Par défaut 86 400 s (Clerk OAuth) : accepté jusqu'à 24 h, refusé au-delà.
        assert_eq!(
            check(with("exp", json!(T0 + 86_400))),
            Verdict::Person("alice".into())
        );
        assert!(refused(check(with("exp", json!(T0 + 86_401)))));

        // Surcharge OIDC_MAX_LIFETIME_SECS=3600 : 1 h accepté, 24 h refusé.
        let strict = OidcConfig::from_lookup(lookup(&[
            ("OIDC_ISSUER", ISS),
            ("OIDC_AUDIENCES", "https://git.acme.test"),
            ("OIDC_MAX_LIFETIME_SECS", "3600"),
        ]))
        .unwrap();
        assert_eq!(strict.max_lifetime, 3600);
        assert_eq!(check_with(&strict, base()), Verdict::Person("alice".into()));
        assert!(refused(check_with(
            &strict,
            with("exp", json!(T0 + 86_400))
        )));

        for bad in ["0", "-10", "abc"] {
            assert!(
                OidcConfig::from_lookup(lookup(&[
                    ("OIDC_ISSUER", ISS),
                    ("OIDC_AUDIENCES", "https://git.acme.test"),
                    ("OIDC_MAX_LIFETIME_SECS", bad),
                ]))
                .is_err(),
                "{bad}"
            );
        }

        let err = ProviderConfig::from_lookup(lookup(&[
            ("IDENTITY_PROVIDER", "dev"),
            ("OIDC_MAX_LIFETIME_SECS", "3600"),
        ]))
        .unwrap_err()
        .to_string();
        assert!(err.contains("OIDC_MAX_LIFETIME_SECS"), "{err}");
    }
}
