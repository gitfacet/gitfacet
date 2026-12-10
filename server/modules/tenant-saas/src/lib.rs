//! Module `tenant-saas` : résolution des espaces de travail SaaS par le plan de contrôle `web`
//! (plan §3.1). Implémente [`TenantResolver`] sous le nom `saas`.
//!
//! Pour chaque requête déjà identifiée, la passerelle demande à `web`
//! (`POST {GITFACET_CONTROL_URL}/api/internal/repo-token`, interface I4) si le sujet Clerk
//! (`user_…`) a accès au dépôt `owner/repo`, et reçoit l'espace de travail, la branche servie et
//! un jeton d'installation GitHub limité à ce dépôt.
//!
//! Clone URLs name the workspace: `<workspace>/gh/<owner>/<repo>.git` (see [`parse_target`]).
//! The legacy `<owner>/<repo>.git` form still resolves, in any of the person's workspaces.
//!
//! Deux caches en mémoire vive seulement :
//!
//! | Cache        | Clé                        | Durée de vie                                   | Taille |
//! |--------------|----------------------------|------------------------------------------------|--------|
//! | Appartenances| `(sujet, chemin)`          | 60 s (positif), 10 s (négatif)                 | 10 000 |
//! | Jetons amont | `(espace de travail, dépôt)`| min(45 min, `expires_at` − 5 min)             | 2 000  |
//!
//! Le cache des jetons n'est consulté qu'après une appartenance positive fraîche : un jeton en
//! cache ne donne jamais accès à quelqu'un dont l'appartenance n'a pas été revérifiée.
//! Aucun jeton n'est écrit sur disque ni au journal ; le type interne du jeton n'implémente ni
//! `Debug` ni `Display`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use base64::Engine as _;
use gitacl_core::{
    valid_branch, valid_tenant_id, AuthenticatedIdentity, RequestTarget, Resolution, Secret,
    TenantContext, TenantError, TenantResolver, UpstreamAccess,
};
use tokio::sync::OnceCell;

/// Durée de vie d'une appartenance positive, par défaut (`GITFACET_MEMBERSHIP_TTL_SECS`).
pub const DEFAULT_MEMBERSHIP_TTL: Duration = Duration::from_secs(60);
/// Durée de vie maximale d'une appartenance négative.
pub const NEGATIVE_TTL: Duration = Duration::from_secs(10);
/// Durée de vie maximale d'un jeton en cache, par défaut (`GITFACET_TOKEN_TTL_SECS`, 45 min).
pub const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(2700);
/// Marge avant l'échéance annoncée par `web` (`expires_at`).
pub const TOKEN_MARGIN: Duration = Duration::from_secs(300);
/// Délai d'un appel à `web`, par défaut (`GITFACET_CONTROL_TIMEOUT_MS`).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(3000);
/// Taille maximale du cache des appartenances.
pub const MAX_MEMBERSHIPS: usize = 10_000;
/// Taille maximale du cache des jetons.
pub const MAX_TOKENS: usize = 2_000;
/// Longueur minimale du secret partagé avec `web`.
pub const MIN_SECRET_LEN: usize = 32;
/// Utilisateur Basic des jetons d'installation GitHub.
pub const TOKEN_USER: &str = "x-access-token";

// ------------------------------------------------------------------ configuration

/// Configuration de [`ClerkSaasResolver`]. `Debug` n'affiche jamais le secret.
#[derive(Clone)]
pub struct SaasConfig {
    /// `GITFACET_CONTROL_URL`, sans `/` final.
    pub control_url: String,
    /// `INTERNAL_API_SECRET`.
    pub secret: Secret,
    /// `GITFACET_MEMBERSHIP_TTL_SECS` (1 à 300, défaut 60).
    pub membership_ttl: Duration,
    /// `GITFACET_TOKEN_TTL_SECS` (60 à 2700, défaut 2700).
    pub token_ttl: Duration,
    /// `GITFACET_CONTROL_TIMEOUT_MS` (défaut 3000).
    pub timeout: Duration,
}

impl std::fmt::Debug for SaasConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaasConfig")
            .field("control_url", &self.control_url)
            .field("secret", &"***")
            .field("membership_ttl", &self.membership_ttl)
            .field("token_ttl", &self.token_ttl)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl SaasConfig {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|n| std::env::var(n).ok())
    }

    /// Lecture de la configuration ; une variable vide vaut une variable absente. Aucun message
    /// d'erreur ne cite la valeur du secret.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var = |n: &str| {
            get(n)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let url = match var("GITFACET_CONTROL_URL") {
            Some(u) => u,
            None => bail!(
                "configuration invalide : GITFACET_CONTROL_URL est obligatoire \
                 (origine du plan de contrôle web, ex. http://web.railway.internal:3000)"
            ),
        };
        let allow_http = var("GITFACET_CONTROL_ALLOW_HTTP").as_deref() == Some("1");
        let control_url = check_control_url(&url, allow_http)?;
        let secret = match get("INTERNAL_API_SECRET").filter(|v| !v.is_empty()) {
            None => bail!("configuration invalide : INTERNAL_API_SECRET est obligatoire"),
            Some(s) if s.chars().count() < MIN_SECRET_LEN => bail!(
                "configuration invalide : INTERNAL_API_SECRET doit compter au moins \
                 {MIN_SECRET_LEN} caractères"
            ),
            Some(s) if s.chars().any(|c| c.is_control() || c.is_whitespace()) => bail!(
                "configuration invalide : INTERNAL_API_SECRET ne doit contenir ni espace ni \
                 caractère de contrôle"
            ),
            Some(s) => Secret::new(s),
        };
        let bounded = |name: &str, default: u64, min: u64, max: u64| -> Result<u64> {
            match var(name) {
                None => Ok(default),
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if (min..=max).contains(&n) => Ok(n),
                    _ => bail!(
                        "configuration invalide : {name} doit valoir de {min} à {max} : {v:?}"
                    ),
                },
            }
        };
        Ok(SaasConfig {
            control_url,
            secret,
            membership_ttl: Duration::from_secs(bounded(
                "GITFACET_MEMBERSHIP_TTL_SECS",
                DEFAULT_MEMBERSHIP_TTL.as_secs(),
                1,
                300,
            )?),
            token_ttl: Duration::from_secs(bounded(
                "GITFACET_TOKEN_TTL_SECS",
                DEFAULT_TOKEN_TTL.as_secs(),
                60,
                2700,
            )?),
            timeout: Duration::from_millis(bounded(
                "GITFACET_CONTROL_TIMEOUT_MS",
                DEFAULT_TIMEOUT.as_millis() as u64,
                1,
                60_000,
            )?),
        })
    }

    /// Durée de vie d'une appartenance négative : 10 s, ou moins si la durée positive est plus
    /// courte.
    pub fn negative_ttl(&self) -> Duration {
        NEGATIVE_TTL.min(self.membership_ttl)
    }
}

/// Origine du plan de contrôle : `https://hôte[:port]`, ou `http://` pour un hôte en
/// `.railway.internal`, un hôte local, ou avec `GITFACET_CONTROL_ALLOW_HTTP=1`. Ni identifiants,
/// ni chemin, ni paramètres. Rend l'origine sans `/` final.
pub fn check_control_url(url: &str, allow_http: bool) -> Result<String> {
    let url = url.trim_end_matches('/');
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => bail!(
            "configuration invalide : GITFACET_CONTROL_URL doit être une adresse http(s) : {url:?}"
        ),
    };
    if rest.is_empty()
        || rest.contains(['/', '?', '#', '@', ' ', '\\'])
        || rest.chars().any(|c| c.is_control() || !c.is_ascii())
    {
        bail!(
            "configuration invalide : GITFACET_CONTROL_URL doit être une origine (schéma, hôte, \
             port), sans identifiants ni chemin : {url:?}"
        );
    }
    let host = host_of(rest).to_ascii_lowercase();
    if host.is_empty() {
        bail!("configuration invalide : GITFACET_CONTROL_URL sans hôte : {url:?}");
    }
    match scheme.as_str() {
        "https" => {}
        "http" => {
            let internal = host.ends_with(".railway.internal");
            let local = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1");
            if !(internal || local || allow_http) {
                bail!(
                    "configuration invalide : GITFACET_CONTROL_URL doit être en https, sauf pour un \
                     hôte en .railway.internal, un hôte local, ou avec \
                     GITFACET_CONTROL_ALLOW_HTTP=1 : {url:?}"
                );
            }
        }
        _ => bail!(
            "configuration invalide : GITFACET_CONTROL_URL doit être une adresse http(s) : {url:?}"
        ),
    }
    Ok(format!("{scheme}://{rest}"))
}

/// Hôte d'une autorité `hôte[:port]` ou `[ipv6][:port]`.
fn host_of(authority: &str) -> &str {
    if let Some(r) = authority.strip_prefix('[') {
        return r.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

// ------------------------------------------------------------------ validation

/// Dépôt SaaS : exactement deux segments, `owner` conforme à `^[a-z0-9][a-z0-9_-]{0,38}$`, le
/// tout en minuscules et conforme à `^[a-z0-9_.-]+/[a-z0-9_.-]+$` (interface I4). Le chemin a
/// déjà passé `RepoPath::parse`.
pub fn normalize_repo(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let (owner, name) = lower.split_once('/')?;
    if name.contains('/') || name.is_empty() {
        return None;
    }
    let ob = owner.as_bytes();
    let owner_ok = !ob.is_empty()
        && ob.len() <= 39
        && (ob[0].is_ascii_lowercase() || ob[0].is_ascii_digit())
        && ob
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'));
    let name_ok = name
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'-'));
    (owner_ok && name_ok).then_some(lower)
}

/// What a SaaS clone URL names: a GitHub repository `owner/name`, and the workspace whose replica
/// it is when the URL says so. The path has already passed `RepoPath::parse`.
///
/// - `<workspace>/gh/<owner>/<name>`: the replica of `owner/name` in workspace `<workspace>`;
/// - `<owner>/<name>` (legacy form, kept so existing clones keep working): `owner/name` in any of
///   the person's workspaces that exposes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaasTarget {
    /// Workspace slug, lowercase.
    pub workspace: Option<String>,
    /// GitHub repository `owner/name`, lowercase.
    pub repo: String,
}

impl SaasTarget {
    /// Key for the membership cache and in-flight calls: the normalized path.
    pub fn key(&self) -> String {
        match &self.workspace {
            Some(ws) => format!("{ws}/gh/{}", self.repo),
            None => self.repo.clone(),
        }
    }
}

/// Parses a repository path into a [`SaasTarget`]; `None` for any other shape.
pub fn parse_target(raw: &str) -> Option<SaasTarget> {
    let lower = raw.to_ascii_lowercase();
    let segs: Vec<&str> = lower.split('/').collect();
    match segs.as_slice() {
        [_, _] => Some(SaasTarget {
            workspace: None,
            repo: normalize_repo(&lower)?,
        }),
        [ws, "gh", owner, name] if is_workspace_slug(ws) => Some(SaasTarget {
            workspace: Some((*ws).to_string()),
            repo: normalize_repo(&format!("{owner}/{name}"))?,
        }),
        _ => None,
    }
}

/// Workspace slug as `web` writes it (`slugify`): `^[a-z0-9][a-z0-9-]{1,38}$`.
pub fn is_workspace_slug(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=39).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Sujet Clerk : `^user_[A-Za-z0-9]+$`.
pub fn is_clerk_user(s: &str) -> bool {
    s.len() <= 255
        && s.strip_prefix("user_")
            .is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Jeton reçu de `web` : ASCII imprimable sans espace, 4096 octets au plus.
fn valid_token(t: &str) -> bool {
    !t.is_empty() && t.len() <= 4096 && t.bytes().all(|c| c.is_ascii_graphic())
}

/// Date RFC 3339 (`2026-12-09T15:04:05Z`, fraction de seconde et décalage `±HH:MM` admis) en
/// secondes depuis l'époque Unix. Analyse minimale, sans dépendance.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 {
        return None;
    }
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' if i + 1 == b.len() => 0,
        sign @ (b'+' | b'-') if i + 6 == b.len() && b[i + 3] == b':' => {
            let (oh, om) = (num(i + 1, 2)?, num(i + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let o = oh * 3600 + om * 60;
            if *sign == b'+' {
                o
            } else {
                -o
            }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second.min(59) - offset)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(y) => 29,
        _ => 28,
    }
}

/// Jours depuis le 1970-01-01 (algorithme « days from civil » de Howard Hinnant).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ------------------------------------------------------------------ caches

/// Jeton amont en cache. Volontairement sans `Debug` ni `Display`.
#[derive(Clone)]
struct UpstreamToken {
    /// Valeur complète de l'en-tête `Authorization` (`Basic …`).
    authorization: Option<String>,
}

#[derive(Clone)]
struct Membership {
    /// `None` : refusé.
    grant: Option<(String, String)>,
    until: Instant,
    at: Instant,
}

struct TokenEntry {
    token: UpstreamToken,
    until: Instant,
    at: Instant,
}

#[derive(Default)]
struct Caches {
    memberships: HashMap<(String, String), Membership>,
    tokens: HashMap<(String, String), TokenEntry>,
    /// Dépôts dont le prochain appel portera `"refresh": true` (après `upstream_denied`).
    refresh: HashSet<String>,
}

/// Résultat partagé d'un appel à `web` (déduplication des appels simultanés).
#[derive(Clone)]
enum Outcome {
    Granted {
        workspace_id: String,
        branch: String,
        token: UpstreamToken,
    },
    Unknown,
    Unavailable(String),
}

type Flight = Arc<OnceCell<Outcome>>;

/// Résolveur des locataires SaaS : une requête par `(sujet, dépôt)` vers `web`, mise en cache.
pub struct ClerkSaasResolver {
    cfg: SaasConfig,
    http: reqwest::Client,
    caches: Mutex<Caches>,
    inflight: Mutex<HashMap<(String, String), Flight>>,
}

impl std::fmt::Debug for ClerkSaasResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let c = self.caches.lock().unwrap();
        f.debug_struct("ClerkSaasResolver")
            .field("cfg", &self.cfg)
            .field("memberships", &c.memberships.len())
            .field("tokens", &c.tokens.len())
            .finish_non_exhaustive()
    }
}

#[derive(serde::Serialize)]
struct RepoTokenRequest<'a> {
    user_id: &'a str,
    /// Workspace slug named by the clone URL; absent for the legacy `owner/name` form.
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<&'a str>,
    repo: &'a str,
    refresh: bool,
}

#[derive(serde::Deserialize)]
struct RepoTokenResponse {
    workspace_id: String,
    workspace_slug: Option<String>,
    repo: String,
    branch: String,
    token: Option<String>,
    expires_at: Option<String>,
}

impl ClerkSaasResolver {
    pub fn from_env() -> Result<Self> {
        Self::new(SaasConfig::from_env()?)
    }

    pub fn new(cfg: SaasConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .connect_timeout(cfg.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(ClerkSaasResolver {
            cfg,
            http,
            caches: Mutex::new(Caches::default()),
            inflight: Mutex::new(HashMap::new()),
        })
    }

    pub fn config(&self) -> &SaasConfig {
        &self.cfg
    }

    /// Réponse depuis les caches : `Some(Ok)` accès, `Some(Err(Unknown))` refus frais, `None`
    /// appel nécessaire.
    fn cached(&self, subject: &str, t: &SaasTarget) -> Option<Result<Resolution, TenantError>> {
        let now = Instant::now();
        let repo = t.repo.as_str();
        let c = self.caches.lock().unwrap();
        let m = c.memberships.get(&(subject.to_string(), t.key()))?;
        if m.until <= now {
            return None;
        }
        let (ws, branch) = match &m.grant {
            None => return Some(Err(TenantError::Unknown)),
            Some(g) => g,
        };
        if c.refresh.contains(repo) {
            return None;
        }
        let key = (ws.clone(), repo.to_string());
        let t = c.tokens.get(&key)?;
        if t.until <= now {
            return None;
        }
        Some(Ok(resolution(ws, repo, branch, &t.token)))
    }

    /// Un seul appel réseau à la fois pour une même clé ; les appels simultanés partagent son
    /// résultat.
    async fn shared_call(&self, subject: &str, t: &SaasTarget) -> Outcome {
        let key = (subject.to_string(), t.key());
        let cell = self
            .inflight
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let out = cell
            .get_or_init(|| async {
                // Un appel concurrent a peut-être rempli les caches entre-temps.
                match self.cached(subject, t) {
                    Some(Ok(r)) => Outcome::Granted {
                        workspace_id: r.tenant.id,
                        branch: r.tenant.branch,
                        token: UpstreamToken {
                            authorization: r.upstream.authorization,
                        },
                    },
                    Some(Err(_)) => Outcome::Unknown,
                    None => self.call(subject, t).await,
                }
            })
            .await
            .clone();
        let mut inflight = self.inflight.lock().unwrap();
        if inflight.get(&key).is_some_and(|c| Arc::ptr_eq(c, &cell)) {
            inflight.remove(&key);
        }
        out
    }

    /// `POST /api/internal/repo-token`, puis mise à jour des caches.
    async fn call(&self, subject: &str, t: &SaasTarget) -> Outcome {
        let repo = t.repo.as_str();
        let key = t.key();
        let refresh = self.caches.lock().unwrap().refresh.contains(repo);
        let url = format!("{}/api/internal/repo-token", self.cfg.control_url);
        let body = RepoTokenRequest {
            user_id: subject,
            workspace: t.workspace.as_deref(),
            repo,
            refresh,
        };
        let mut attempt = 0;
        let resp = loop {
            attempt += 1;
            let r = self
                .http
                .post(&url)
                .header(
                    reqwest::header::AUTHORIZATION,
                    format!("Bearer {}", self.cfg.secret.expose()),
                )
                .json(&body)
                .send()
                .await;
            match r {
                Ok(resp) => break resp,
                Err(e) if attempt < 2 => {
                    tracing::warn!(%repo, "plan de contrôle injoignable, nouvel essai : {}", describe(&e));
                }
                Err(e) => {
                    return Outcome::Unavailable(format!(
                        "plan de contrôle injoignable : {}",
                        describe(&e)
                    ))
                }
            }
        };
        let status = resp.status().as_u16();
        match status {
            200 => {}
            403 => {
                self.remember(subject, &key, None);
                return Outcome::Unknown;
            }
            400 => {
                tracing::error!(%repo, "le plan de contrôle a refusé la demande comme mal formée (400) : défaut de la passerelle");
                return Outcome::Unknown;
            }
            401 => {
                tracing::error!(
                    "ALERTE configuration : le plan de contrôle refuse le secret partagé (401) ; \
                     INTERNAL_API_SECRET diffère entre gateway et web"
                );
                return Outcome::Unavailable(
                    "plan de contrôle : secret partagé refusé (401)".into(),
                );
            }
            other => {
                return Outcome::Unavailable(format!("plan de contrôle : réponse {other}"));
            }
        }
        let parsed: RepoTokenResponse = match resp.bytes().await {
            Ok(b) if b.len() <= 64 * 1024 => match serde_json::from_slice(&b) {
                Ok(p) => p,
                Err(_) => {
                    return Outcome::Unavailable("plan de contrôle : réponse 200 illisible".into())
                }
            },
            Ok(_) => {
                return Outcome::Unavailable("plan de contrôle : réponse 200 trop longue".into())
            }
            Err(e) => {
                return Outcome::Unavailable(format!(
                    "plan de contrôle : lecture de la réponse : {}",
                    describe(&e)
                ))
            }
        };
        if !valid_tenant_id(&parsed.workspace_id) {
            return Outcome::Unavailable("plan de contrôle : workspace_id non conforme".into());
        }
        if parsed.repo != repo {
            return Outcome::Unavailable(
                "plan de contrôle : dépôt rendu différent du dépôt demandé".into(),
            );
        }
        if let Some(ws) = &t.workspace {
            if parsed.workspace_slug.as_deref() != Some(ws.as_str()) {
                return Outcome::Unavailable(
                    "plan de contrôle : espace de travail rendu différent de celui demandé".into(),
                );
            }
        }
        if !valid_branch(&parsed.branch) {
            return Outcome::Unavailable("plan de contrôle : branche non conforme".into());
        }
        let now_unix = unix_now();
        let (token, token_life) = match (&parsed.token, &parsed.expires_at) {
            (Some(t), Some(exp)) => {
                if !valid_token(t) {
                    return Outcome::Unavailable("plan de contrôle : jeton non conforme".into());
                }
                let Some(exp) = parse_rfc3339(exp) else {
                    return Outcome::Unavailable("plan de contrôle : expires_at illisible".into());
                };
                let left = exp - TOKEN_MARGIN.as_secs() as i64 - now_unix;
                let life = if left <= 0 {
                    Duration::ZERO
                } else {
                    self.cfg.token_ttl.min(Duration::from_secs(left as u64))
                };
                (Some(basic_token(t)), life)
            }
            (Some(t), None) => {
                if !valid_token(t) {
                    return Outcome::Unavailable("plan de contrôle : jeton non conforme".into());
                }
                (Some(basic_token(t)), Duration::ZERO)
            }
            (None, _) => (None, Duration::ZERO),
        };
        let token = UpstreamToken {
            authorization: token,
        };
        let grant = (parsed.workspace_id.clone(), parsed.branch.clone());
        {
            let now = Instant::now();
            let mut c = self.caches.lock().unwrap();
            if refresh {
                c.refresh.remove(repo);
            }
            let key = (grant.0.clone(), repo.to_string());
            if token_life.is_zero() {
                c.tokens.remove(&key);
            } else {
                if c.tokens.len() >= MAX_TOKENS && !c.tokens.contains_key(&key) {
                    c.tokens.retain(|_, t| t.until > now);
                    if c.tokens.len() >= MAX_TOKENS {
                        evict_oldest(&mut c.tokens, |t| t.at);
                    }
                }
                c.tokens.insert(
                    key,
                    TokenEntry {
                        token: token.clone(),
                        until: now + token_life,
                        at: now,
                    },
                );
            }
        }
        self.remember(subject, &key, Some(grant.clone()));
        Outcome::Granted {
            workspace_id: grant.0,
            branch: grant.1,
            token,
        }
    }

    /// `key` is [`SaasTarget::key`].
    fn remember(&self, subject: &str, key: &str, grant: Option<(String, String)>) {
        let now = Instant::now();
        let ttl = if grant.is_some() {
            self.cfg.membership_ttl
        } else {
            self.cfg.negative_ttl()
        };
        let key = (subject.to_string(), key.to_string());
        let mut c = self.caches.lock().unwrap();
        if c.memberships.len() >= MAX_MEMBERSHIPS && !c.memberships.contains_key(&key) {
            c.memberships.retain(|_, m| m.until > now);
            if c.memberships.len() >= MAX_MEMBERSHIPS {
                evict_oldest(&mut c.memberships, |m| m.at);
            }
        }
        c.memberships.insert(
            key,
            Membership {
                grant,
                until: now + ttl,
                at: now,
            },
        );
    }

    #[cfg(test)]
    fn cache_sizes(&self) -> (usize, usize) {
        let c = self.caches.lock().unwrap();
        (c.memberships.len(), c.tokens.len())
    }

    #[cfg(test)]
    fn token_life(&self, ws: &str, repo: &str) -> Option<Duration> {
        let c = self.caches.lock().unwrap();
        c.tokens
            .get(&(ws.to_string(), repo.to_string()))
            .map(|t| t.until.saturating_duration_since(Instant::now()))
    }
}

fn evict_oldest<V>(map: &mut HashMap<(String, String), V>, at: impl Fn(&V) -> Instant) {
    if let Some(k) = map
        .iter()
        .min_by_key(|(_, v)| at(v))
        .map(|(k, _)| k.clone())
    {
        map.remove(&k);
    }
}

fn basic_token(token: &str) -> String {
    let raw = format!("{TOKEN_USER}:{token}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw)
    )
}

fn resolution(ws: &str, repo: &str, branch: &str, token: &UpstreamToken) -> Resolution {
    Resolution {
        tenant: TenantContext {
            id: ws.to_string(),
            repo: repo.to_string(),
            branch: branch.to_string(),
        },
        upstream: UpstreamAccess {
            authorization: token.authorization.clone(),
        },
    }
}

/// Erreur réseau sans l'adresse complète ni aucun en-tête.
fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "délai dépassé".into()
    } else if e.is_connect() {
        "connexion impossible".into()
    } else if e.is_decode() || e.is_body() {
        "réponse illisible".into()
    } else {
        "erreur de transport".into()
    }
}

impl TenantResolver for ClerkSaasResolver {
    fn name(&self) -> &'static str {
        "saas"
    }

    async fn resolve(
        &self,
        target: &RequestTarget<'_>,
        identity: &AuthenticatedIdentity,
    ) -> Result<Resolution, TenantError> {
        let Some(t) = parse_target(target.repo_path.as_str()) else {
            return Err(TenantError::Unknown);
        };
        let subject = identity.external_subject.as_str();
        if !is_clerk_user(subject) {
            return Err(TenantError::Unknown);
        }
        if let Some(r) = self.cached(subject, &t) {
            return r;
        }
        match self.shared_call(subject, &t).await {
            Outcome::Granted {
                workspace_id,
                branch,
                token,
            } => Ok(resolution(&workspace_id, &t.repo, &branch, &token)),
            Outcome::Unknown => Err(TenantError::Unknown),
            Outcome::Unavailable(why) => Err(TenantError::Unavailable(why)),
        }
    }

    async fn upstream_denied(&self, tenant: &TenantContext) {
        let mut c = self.caches.lock().unwrap();
        c.tokens.remove(&(tenant.id.clone(), tenant.repo.clone()));
        if c.refresh.len() < MAX_TOKENS {
            c.refresh.insert(tenant.repo.clone());
        }
        tracing::warn!(
            tenant = %tenant.id,
            repo = %tenant.repo,
            "jeton amont refusé : oublié, le prochain appel demandera un jeton neuf"
        );
    }

    async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
        let url = format!("{}/api/health", self.cfg.control_url);
        match self.http.get(&url).send().await {
            Ok(r) if r.status().as_u16() == 200 => Ok(None),
            Ok(r) => Err(TenantError::Unavailable(format!(
                "plan de contrôle : /api/health a répondu {}",
                r.status().as_u16()
            ))),
            Err(e) => Err(TenantError::Unavailable(format!(
                "plan de contrôle : /api/health : {}",
                describe(&e)
            ))),
        }
    }
}

#[cfg(test)]
mod tests;
