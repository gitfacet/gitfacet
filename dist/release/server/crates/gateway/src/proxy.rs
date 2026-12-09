//! Routage Git Smart HTTP : authentifie, lit la tête H, compile le filtre aux règles de H,
//! relaie vers l'adresse de josh épinglée sur H et réécrit l'annonce des références.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, Method, Request, Response, StatusCode};
use base64::Engine;

use crate::acl_store::{AclStore, Bounded, JoshSource, RulesError, RulesSource, ViewError};
use crate::config::Config;
use crate::identity::{Provider, Verdict};
use crate::limits::{josh_pack_count, Limits, MAX_JOSH_PACKS, READY_TTL};
use crate::pktline::{self, PktError, UploadRequest};
use crate::secret::loggable;
use acl::PeriodError;

/// Durée pendant laquelle une annonce faite à une identité reste utilisable pour la demande
/// d'objets qui la suit (un clone ou un fetch : quelques requêtes en quelques secondes).
/// Ce n'est pas une durée de vie des règles : la demande est servie au commit annoncé,
/// avec les règles de ce même commit.
pub const ANNOUNCE_RETENTION: Duration = Duration::from_secs(300);
const ANNOUNCES_KEPT: usize = 4096;
/// Taille maximale d'une demande d'objets (liste des `want` et `have`), décompressée.
const MAX_REQUEST_BODY: usize = 32 << 20;
/// Taille maximale d'une annonce de josh (deux références attendues).
const MAX_ADVERTISEMENT: usize = 1 << 20;
/// Attente maximale du corps d'une demande d'objets.
const UPLOAD_BODY_WAIT: Duration = Duration::from_secs(30);

/// État du durcissement de josh, vu par la passerelle.
pub const JOSH_UNKNOWN: u8 = 0;
pub const JOSH_HARDENED: u8 = 1;
pub const JOSH_UNSAFE: u8 = 2;

pub struct App<S = JoshSource> {
    pub cfg: Config,
    pub store: AclStore<S>,
    pub http: reqwest::Client,
    /// (identité, identifiant annoncé sous `refs/heads/<branche>`) → (commit H, moment).
    pub announced: Mutex<Bounded<(String, String), (String, Instant)>>,
    /// Aucune demande d'objets n'est relayée tant que josh n'a pas été vu durci.
    pub josh: AtomicU8,
    /// Brique d'identité : « qui a fait cette requête ? ».
    pub identity: Provider,
    /// Limites de ressources (pushs simultanés, débit, mémoire de `/ready`).
    pub limits: Limits,
    /// Dernière tête de la branche lue par une requête : invalide la mémoire de `/ready`.
    pub last_head: Mutex<Option<String>>,
}

impl<S: RulesSource> App<S> {
    pub fn new(cfg: Config, store: AclStore<S>, http: reqwest::Client, identity: Provider) -> Self {
        let limits = Limits::new(cfg.limits);
        App {
            limits,
            last_head: Mutex::new(None),
            cfg,
            store,
            http,
            identity,
            announced: Mutex::new(Bounded::new(ANNOUNCES_KEPT)),
            josh: AtomicU8::new(JOSH_UNKNOWN),
        }
    }

    fn remember(&self, user: &str, tip: &str, head: &str) {
        self.announced.lock().unwrap().insert(
            (user.to_string(), tip.to_string()),
            (head.to_string(), Instant::now()),
        );
    }

    /// Commit H auquel `tip` a été annoncé à `user`, s'il l'a été récemment.
    fn announced_head(&self, user: &str, wants: &[String]) -> Option<String> {
        let table = self.announced.lock().unwrap();
        wants.iter().find_map(|w| {
            table
                .get(&(user.to_string(), w.clone()))
                .filter(|(_, at)| at.elapsed() < ANNOUNCE_RETENTION)
                .map(|(h, _)| h)
        })
    }

    /// Note le résultat du contrôle des capacités de josh. Un josh non durci coupe le service.
    pub fn josh_checked(&self, r: &Result<(), PktError>) {
        match r {
            Ok(()) => {
                let _ = self.josh.compare_exchange(
                    JOSH_UNKNOWN,
                    JOSH_HARDENED,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
            }
            Err(e @ PktError::NotHardened(_)) => {
                if self.josh.swap(JOSH_UNSAFE, Ordering::SeqCst) != JOSH_UNSAFE {
                    tracing::error!("{e} ; service coupé");
                }
            }
            Err(_) => {}
        }
    }
}

/// En-têtes du client transmis à Josh. Ni `Authorization`, ni `Git-Protocol` (josh est
/// toujours interrogé en v0), ni `Content-Encoding` (la passerelle décode le corps).
const REQUEST_HEADERS: &[&str] = &["content-type", "accept", "accept-encoding", "user-agent"];
/// En-têtes de Josh renvoyés au client pour une demande d'objets.
const RESPONSE_HEADERS: &[&str] = &["content-type", "content-encoding"];

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// `GET …/info/refs?service=git-upload-pack`.
    Advertise,
    /// `POST …/git-upload-pack`.
    Upload,
    /// `GET …/info/refs?service=git-receive-pack`.
    ReceiveAdvertise,
    /// `POST …/git-receive-pack`.
    ReceivePack,
    NotFound,
}

/// Associe une requête à une route. Seul le dépôt configuré est servi, sans filtre dans l'URL.
pub fn route(repo: &str, method: &Method, path: &str, query: Option<&str>) -> Route {
    let Some(rest) = path
        .strip_prefix('/')
        .and_then(|p| p.strip_prefix(repo))
        .and_then(|p| p.strip_prefix(".git/"))
    else {
        return Route::NotFound;
    };
    // Un seul paramètre `service` : en double, la requête est ambiguë (T-URL-05).
    let mut services = query
        .into_iter()
        .flat_map(|q| q.split('&'))
        .filter_map(|kv| kv.strip_prefix("service="));
    let service = match (services.next(), services.next()) {
        (Some(s), None) => Some(s),
        _ => None,
    };
    match (method, rest, service) {
        (&Method::GET, "info/refs", Some("git-upload-pack")) => Route::Advertise,
        (&Method::POST, "git-upload-pack", _) => Route::Upload,
        (&Method::GET, "info/refs", Some("git-receive-pack")) => Route::ReceiveAdvertise,
        (&Method::POST, "git-receive-pack", _) => Route::ReceivePack,
        _ => Route::NotFound,
    }
}

/// `(utilisateur, mot de passe)` de `Authorization: Basic`. Le jeton est le mot de passe.
pub fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, b64) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let raw = String::from_utf8(raw).ok()?;
    let (user, password) = raw.split_once(':').unwrap_or((raw.as_str(), ""));
    Some((user.to_string(), password.to_string()))
}

pub(crate) fn no_store(mut r: Response<Body>) -> Response<Body> {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store, private".parse().unwrap());
    h.insert(header::VARY, "Authorization".parse().unwrap());
    r
}

pub(crate) fn text(status: StatusCode, msg: &str) -> Response<Body> {
    no_store(
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Body::from(format!("{msg}\n")))
            .unwrap(),
    )
}

fn unauthorized() -> Response<Body> {
    let mut r = text(StatusCode::UNAUTHORIZED, "authentification requise");
    r.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        "Basic realm=\"git-acl\"".parse().unwrap(),
    );
    r
}

pub(crate) fn unavailable() -> Response<Body> {
    text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl : règles d'accès indisponibles",
    )
}

pub(crate) fn bad_gateway() -> Response<Body> {
    text(
        StatusCode::BAD_GATEWAY,
        "git-acl : serveur Git indisponible",
    )
}

/// Filtre de `user` au commit `head` (coupure dans le temps comprise), ou la réponse de refus.
pub(crate) async fn filter_at<S: RulesSource>(
    app: &App<S>,
    user: &str,
    head: &str,
) -> Result<String, Response<Body>> {
    match app.store.view_at(head, user).await {
        Ok(Some(v)) => Ok(v.filter),
        Ok(None) => {
            tracing::info!(%user, %head, "aucun accès");
            Err(text(
                StatusCode::FORBIDDEN,
                "git-acl : aucun accès à ce dépôt",
            ))
        }
        Err(ViewError::Rules(e)) => {
            if matches!(e, RulesError::Unavailable(_)) {
                tracing::error!(%user, %head, "{e}");
            }
            Err(unavailable())
        }
        Err(ViewError::Period(PeriodError::Compile(e))) => {
            tracing::error!(%user, %head, "compilation du filtre impossible : {e}");
            Err(text(
                StatusCode::INTERNAL_SERVER_ERROR,
                "git-acl : règles non compilables",
            ))
        }
        Err(ViewError::Period(e)) => {
            // Journal sans filtre ni chemin : la cause, le nombre de périodes, la longueur.
            tracing::error!(%user, %head, "vue indisponible : {e}");
            Err(text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl : vue indisponible : prévenez un super-admin",
            ))
        }
        Err(e @ ViewError::NonLinear { .. }) => {
            tracing::error!(%user, %head, "{e}");
            Err(text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl : historique non linéaire sur main : coupure dans le temps non sûre",
            ))
        }
    }
}

pub(crate) async fn current_head<S: RulesSource>(app: &App<S>) -> Result<String, Response<Body>> {
    let head = app.store.head().await.map_err(|e| {
        tracing::error!("tête de {} illisible : {e}", app.cfg.branch);
        unavailable()
    })?;
    *app.last_head.lock().unwrap() = Some(head.clone());
    Ok(head)
}

/// Filtre pour un journal d'information : longueur et début de son empreinte SHA-256 (le
/// texte du filtre nomme des chemins ; il n'est journalisé qu'au niveau `debug`).
pub(crate) fn filter_id(filter: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, filter.as_bytes());
    d.as_ref()[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// Longueur maximale chemin + paramètres (T-DOS-11) : bien au-delà de toute adresse Git.
const MAX_URI_LEN: usize = 8 * 1024;

/// Chemin qui ressemble à une requête Git (SEC-17) : authentifié avant de répondre 404, pour
/// ne pas révéler à un anonyme quels dépôts existent.
fn git_shaped(path: &str) -> bool {
    path.contains("/info/refs")
        || path.ends_with("/git-upload-pack")
        || path.ends_with("/git-receive-pack")
}

pub async fn handle(State(app): State<Arc<App>>, req: Request<Body>) -> Response<Body> {
    handle_with(app, req).await
}

pub async fn handle_with<S: RulesSource>(app: Arc<App<S>>, req: Request<Body>) -> Response<Body> {
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(str::to_string);
    if path.len() + query.as_deref().map_or(0, str::len) > MAX_URI_LEN {
        return text(StatusCode::URI_TOO_LONG, "git-acl : adresse trop longue");
    }

    if path == "/ready" {
        return ready(&app).await;
    }
    if path == "/healthz" {
        // Vivant (le processus répond) ; l'aptitude à servir est `/ready`.
        return text(StatusCode::OK, "ok");
    }
    if path == PROTECTED_RESOURCE_PATH && req.method() == Method::GET {
        return protected_resource(&app);
    }

    let route = route(&app.cfg.repo, req.method(), &path, query.as_deref());
    if route == Route::NotFound && !git_shaped(&path) {
        return text(StatusCode::NOT_FOUND, "introuvable");
    }

    let Some((basic_user, password)) = basic_credentials(req.headers()) else {
        return unauthorized();
    };
    let user = match app.identity.identify(&basic_user, &password).await {
        Verdict::Person(id) => id,
        Verdict::Refused(why) => {
            tracing::info!(
                provider = app.identity.name(),
                "jeton refusé : {}",
                loggable(&why, 200)
            );
            return unauthorized();
        }
        Verdict::Unavailable(why) => {
            // Pas de WWW-Authenticate : git ne doit pas effacer le jeton enregistré.
            tracing::error!(
                provider = app.identity.name(),
                "identité indisponible : {}",
                loggable(&why, 200)
            );
            return text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl : fournisseur d'identité indisponible",
            );
        }
    };
    if app.josh.load(Ordering::SeqCst) == JOSH_UNSAFE {
        return unavailable();
    }

    match route {
        Route::Advertise => advertise(&app, &user).await,
        Route::Upload => upload(&app, &user, req).await,
        Route::ReceiveAdvertise => crate::push::advertise(&app, &user).await,
        Route::ReceivePack => crate::push::receive(&app, &user, req).await,
        Route::NotFound => text(StatusCode::NOT_FOUND, "introuvable"),
    }
}

/// Découverte pour la CLI (RFC 9728) : émetteur OIDC et client OAuth de `gfct auth login`.
pub const PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource";

/// L'adresse annoncée vient de `PUBLIC_URL` (obligatoire en OIDC), jamais de l'en-tête `Host`
/// (SEC-13). Le jeton n'est accepté que comme mot de passe HTTP Basic : aucun
/// `bearer_methods_supported` n'est annoncé (la CLI ne le lit pas).
fn protected_resource<S: RulesSource>(app: &App<S>) -> Response<Body> {
    let Some(oidc) = app.identity.oidc_config() else {
        return text(StatusCode::NOT_FOUND, "introuvable");
    };
    let Some(resource) = app.cfg.public_url.clone() else {
        tracing::error!("PUBLIC_URL absent : découverte indisponible");
        return text(
            StatusCode::SERVICE_UNAVAILABLE,
            "git-acl : PUBLIC_URL non configuré",
        );
    };
    let mut doc = serde_json::json!({
        "resource": resource,
        "resource_name": "GitFacet",
        "authorization_servers": [oidc.issuer],
    });
    if let Some(id) = &oidc.cli_client_id {
        doc["gitfacet_cli_client_id"] = id.clone().into();
    }
    if let Some(secret) = &oidc.cli_client_secret {
        doc["gitfacet_cli_client_secret"] = secret.clone().into();
    }
    no_store(
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(doc.to_string()))
            .unwrap(),
    )
}

/// Aptitude à servir. Un succès est gardé `READY_TTL` tant que la tête vue par les requêtes ne
/// change pas ; un échec n'est jamais gardé. Une seule sonde à la fois (SEC-15).
async fn ready<S: RulesSource>(app: &App<S>) -> Response<Body> {
    if app.josh.load(Ordering::SeqCst) != JOSH_HARDENED {
        return text(StatusCode::SERVICE_UNAVAILABLE, "pas prêt");
    }
    if let Some(dir) = &app.cfg.josh_local_dir {
        let packs = josh_pack_count(dir);
        if packs > MAX_JOSH_PACKS {
            tracing::warn!(packs, "dépôt interne de josh trop fragmenté");
            return text(StatusCode::SERVICE_UNAVAILABLE, "josh : trop de paquets");
        }
    }
    let mut cache = app.limits.ready.lock().await;
    let seen = app.last_head.lock().unwrap().clone();
    if let Some((at, head)) = cache.as_ref() {
        if at.elapsed() < READY_TTL && seen.as_deref().is_none_or(|s| s == head) {
            return text(StatusCode::OK, "ok");
        }
    }
    *cache = None;
    if !app.identity.is_ready().await {
        return text(
            StatusCode::SERVICE_UNAVAILABLE,
            "fournisseur d'identité indisponible",
        );
    }
    let head = match current_head(app).await {
        Ok(h) => h,
        Err(_) => return text(StatusCode::SERVICE_UNAVAILABLE, "règles indisponibles"),
    };
    if app.store.rules_at(&head).await.is_ok() {
        *cache = Some((Instant::now(), head));
        text(StatusCode::OK, "ok")
    } else {
        text(StatusCode::SERVICE_UNAVAILABLE, "règles indisponibles")
    }
}

/// `GET info/refs` : tête H, règles de H, filtre, annonce de la vue de H, réécrite.
async fn advertise<S: RulesSource>(app: &App<S>, user: &str) -> Response<Body> {
    let head = match current_head(app).await {
        Ok(h) => h,
        Err(r) => return r,
    };
    let filter = match filter_at(app, user, &head).await {
        Ok(f) => f,
        Err(r) => return r,
    };
    tracing::info!(%user, %head, filter_len = filter.len(), filter_sha = %filter_id(&filter), rest = %"info/refs", "fetch");
    tracing::debug!(%user, %head, %filter, "fetch : filtre");
    let adv = match pinned_advertisement(app, user, &head, &filter).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if let Some(tip) = &adv.tip {
        app.remember(user, tip, &head);
    }
    no_store(
        Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                "application/x-git-upload-pack-advertisement",
            )
            .body(Body::from(adv.body))
            .unwrap(),
    )
}

/// Annonce de la vue `filter` au commit `head` lue chez josh, réécrite et contrôlée
/// (durcissement de josh compris).
pub(crate) async fn pinned_advertisement<S: RulesSource>(
    app: &App<S>,
    user: &str,
    head: &str,
    filter: &str,
) -> Result<pktline::Advertisement, Response<Body>> {
    let url = format!(
        "{}/info/refs?service=git-upload-pack",
        app.cfg.josh_pinned_url(head, filter)
    );
    let mut out = app.http.get(&url);
    if let Some(auth) = &app.cfg.upstream_auth {
        out = out.header("authorization", auth.expose());
    }
    let resp = match out.send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(%user, "josh-proxy injoignable : {e:#}");
            return Err(bad_gateway());
        }
    };
    let status = resp.status();
    let encoding = resp
        .headers()
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let raw = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => {
            tracing::error!(%user, "annonce de josh interrompue : {e:#}");
            return Err(bad_gateway());
        }
    };
    if !status.is_success() {
        tracing::error!(%user, %head, %status, "josh refuse l'annonce : {}",
            loggable(&String::from_utf8_lossy(&raw), 300));
        return Err(bad_gateway());
    }
    let rewritten = pktline::decode_body(&raw, encoding.as_deref(), MAX_ADVERTISEMENT)
        .and_then(|b| pktline::rewrite_advertisement(&b, head, &app.cfg.branch));
    app.josh_checked(&rewritten.as_ref().map(|_| ()).map_err(Clone::clone));
    match rewritten {
        Ok(a) => Ok(a),
        Err(e @ PktError::NotHardened(_)) => {
            tracing::error!(%user, "{e}");
            Err(unavailable())
        }
        Err(e) => {
            tracing::error!(%user, %head, "annonce de josh refusée : {e}");
            Err(bad_gateway())
        }
    }
}

/// `POST git-upload-pack` : servi au commit H auquel l'identifiant demandé a été annoncé à
/// cette identité ; à défaut, à la tête actuelle. Dans les deux cas, le filtre vient des
/// règles du même H que l'adresse épinglée.
async fn upload<S: RulesSource>(app: &App<S>, user: &str, req: Request<Body>) -> Response<Body> {
    if app.josh.load(Ordering::SeqCst) != JOSH_HARDENED {
        tracing::warn!(%user, "demande d'objets avant toute vérification du durcissement de josh");
        return unavailable();
    }
    let (parts, body) = req.into_parts();
    let raw = match tokio::time::timeout(
        UPLOAD_BODY_WAIT,
        axum::body::to_bytes(body, MAX_REQUEST_BODY),
    )
    .await
    {
        Ok(Ok(b)) => b,
        Err(_) => return text(StatusCode::REQUEST_TIMEOUT, "git-acl : demande trop lente"),
        Ok(Err(_)) => {
            return text(
                StatusCode::PAYLOAD_TOO_LARGE,
                "git-acl : demande trop volumineuse",
            )
        }
    };
    let encoding = parts
        .headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let plain = match pktline::decode_body(&raw, encoding, MAX_REQUEST_BODY) {
        Ok(b) => b,
        Err(e) => {
            tracing::info!(%user, "demande d'objets illisible : {e}");
            return text(StatusCode::BAD_REQUEST, "git-acl : demande illisible");
        }
    };
    let wants = match pktline::parse_upload_request(&plain) {
        Ok(UploadRequest::V0 { wants }) => wants,
        Ok(UploadRequest::V2) => {
            return text(
                StatusCode::BAD_REQUEST,
                "git-acl : protocole v2 non annoncé, utiliser v0",
            )
        }
        Err(e) => {
            tracing::info!(%user, "demande d'objets illisible : {e}");
            return text(StatusCode::BAD_REQUEST, "git-acl : demande illisible");
        }
    };

    // Chaque `want` doit être la pointe de la vue annoncée à cette identité : en HTTP (sans
    // état), git upload-pack chez josh sert tout objet atteignable depuis ses références
    // internes, vues non filtrées comprises (SEC-01, mesuré par T-SHA-02).
    let announced = app.announced_head(user, &wants).filter(|h| {
        wants
            .iter()
            .all(|w| app.announced_head(user, std::slice::from_ref(w)).as_ref() == Some(h))
    });
    let (head, pinned, filter) = match announced {
        Some(h) => match filter_at(app, user, &h).await {
            Ok(f) => (h, "annonce", f),
            Err(r) => return r,
        },
        None => {
            let head = match current_head(app).await {
                Ok(h) => h,
                Err(r) => return r,
            };
            let filter = match filter_at(app, user, &head).await {
                Ok(f) => f,
                Err(r) => return r,
            };
            let adv = match pinned_advertisement(app, user, &head, &filter).await {
                Ok(a) => a,
                Err(r) => return r,
            };
            match &adv.tip {
                Some(tip) if wants.iter().all(|w| w == tip) => {
                    app.remember(user, tip, &head);
                    (head, "tête", filter)
                }
                _ => {
                    tracing::warn!(%user, wants = wants.len(), "demande d'objets non annoncés refusée");
                    return text(StatusCode::FORBIDDEN, "git-acl : objet non annoncé");
                }
            }
        }
    };
    let url = format!(
        "{}/git-upload-pack",
        app.cfg.josh_pinned_url(&head, &filter)
    );
    tracing::info!(%user, %head, filter_len = filter.len(), filter_sha = %filter_id(&filter), rest = %"git-upload-pack", commit = %pinned, "fetch");
    tracing::debug!(%user, %head, %filter, "fetch : filtre");

    let mut out = app.http.post(&url);
    for name in REQUEST_HEADERS {
        for v in parts.headers.get_all(*name) {
            out = out.header(*name, v.as_bytes());
        }
    }
    if let Some(auth) = &app.cfg.upstream_auth {
        out = out.header("authorization", auth.expose());
    }
    let resp = match out.body(plain).send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(%user, "josh-proxy injoignable : {e:#}");
            return bad_gateway();
        }
    };
    if resp.status() != reqwest::StatusCode::OK {
        let status = resp.status();
        let body = resp.bytes().await.unwrap_or_default();
        tracing::error!(%user, %head, %status, "josh refuse la demande d'objets : {}",
            loggable(&String::from_utf8_lossy(&body), 300));
        return bad_gateway();
    }
    let mut builder = Response::builder().status(resp.status().as_u16());
    for name in RESPONSE_HEADERS {
        for v in resp.headers().get_all(*name) {
            builder = builder.header(HeaderName::from_static(name), v.as_bytes());
        }
    }
    no_store(
        builder
            .body(Body::from_stream(resp.bytes_stream()))
            .unwrap(),
    )
}

/// Vérifie le durcissement de josh avant d'ouvrir le service : lit l'annonce de la vue des
/// droits à la tête et refuse les capacités d'un josh non durci. Réessaie tant que josh ou le
/// dépôt ne répondent pas. Renvoie une erreur si josh n'est pas durci.
pub async fn check_josh<S: RulesSource>(app: &App<S>) -> Result<(), PktError> {
    let head = app
        .store
        .head()
        .await
        .map_err(|e| PktError::Encoding(e.to_string()))?;
    let url = format!(
        "{}/info/refs?service=git-upload-pack",
        app.cfg.josh_pinned_url(&head, acl::ACL_FILTER)
    );
    let mut out = app.http.get(&url);
    if let Some(auth) = &app.cfg.upstream_auth {
        out = out.header("authorization", auth.expose());
    }
    let resp = out
        .send()
        .await
        .map_err(|e| PktError::Encoding(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(PktError::Encoding(format!(
            "josh a répondu {}",
            resp.status()
        )));
    }
    let body = resp
        .bytes()
        .await
        .map_err(|e| PktError::Encoding(e.to_string()))?;
    let r = pktline::rewrite_advertisement(&body, &head, &app.cfg.branch).map(|_| ());
    app.josh_checked(&r);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: &str = "etdej/git-acl-demo";

    #[test]
    fn duplicate_service_is_not_routed() {
        let q = Some("service=git-upload-pack&service=git-receive-pack");
        assert_eq!(
            route(
                "private/depot",
                &Method::GET,
                "/private/depot.git/info/refs",
                q
            ),
            Route::NotFound
        );
    }

    #[test]
    fn routes() {
        let get = Method::GET;
        let post = Method::POST;
        assert_eq!(
            route(
                R,
                &get,
                "/etdej/git-acl-demo.git/info/refs",
                Some("service=git-upload-pack")
            ),
            Route::Advertise
        );
        assert_eq!(
            route(R, &post, "/etdej/git-acl-demo.git/git-upload-pack", None),
            Route::Upload
        );
        assert_eq!(
            route(
                R,
                &get,
                "/etdej/git-acl-demo.git/info/refs",
                Some("service=git-receive-pack")
            ),
            Route::ReceiveAdvertise
        );
        assert_eq!(
            route(R, &post, "/etdej/git-acl-demo.git/git-receive-pack", None),
            Route::ReceivePack
        );
        // Filtre ou commit forgé par le client : refusé.
        assert_eq!(
            route(
                R,
                &get,
                "/etdej/git-acl-demo.git:/.git/info/refs",
                Some("service=git-upload-pack")
            ),
            Route::NotFound
        );
        assert_eq!(
            route(
                R,
                &get,
                "/etdej/git-acl-demo.git@0123456789012345678901234567890123456789.git/info/refs",
                Some("service=git-upload-pack")
            ),
            Route::NotFound
        );
        assert_eq!(
            route(
                R,
                &get,
                "/etdej/other.git/info/refs",
                Some("service=git-upload-pack")
            ),
            Route::NotFound
        );
        assert_eq!(
            route(R, &get, "/etdej/git-acl-demo.git/info/lfs", None),
            Route::NotFound
        );
        assert_eq!(
            route(R, &get, "/etdej/git-acl-demo.git/info/refs", None),
            Route::NotFound
        );
    }

    fn auth(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, v.parse().unwrap());
        h
    }

    #[test]
    fn basic_auth_credentials() {
        let enc = |s: &str| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(s)
            )
        };
        let c = |u: &str, p: &str| Some((u.to_string(), p.to_string()));
        assert_eq!(basic_credentials(&auth(&enc("claire:x"))), c("claire", "x"));
        assert_eq!(basic_credentials(&auth(&enc("claire"))), c("claire", ""));
        assert_eq!(basic_credentials(&auth(&enc("x:a.b:c"))), c("x", "a.b:c"));
        assert_eq!(basic_credentials(&auth("Bearer abc")), None);
        assert_eq!(basic_credentials(&HeaderMap::new()), None);
    }

    // ---- Passerelle complète devant un faux josh (serveur HTTP local) et une fausse source.

    use crate::pktline::{push_data, push_flush};

    const H1: &str = "1111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222";
    const HBAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const CAPS: &str = "multi_ack thin-pack side-band side-band-64k ofs-delta shallow no-done";

    struct Src {
        head: Mutex<String>,
    }
    fn rules(rh: &str) -> Vec<(String, String)> {
        vec![
            (
                ".org/admins.yaml".into(),
                "version: 1\nadmins:\n  - etienne\n".into(),
            ),
            (
                ".org/groups/rh.yaml".into(),
                "version: 1\nmembers:\n  - claire\n".into(),
            ),
            (
                ".permissions".into(),
                "version: 2\ngrants:\n  \"@rh\": read\n".into(),
            ),
            ("rh/.permissions".into(), rh.into()),
        ]
    }
    impl RulesSource for Src {
        async fn head(&self) -> anyhow::Result<String> {
            Ok(self.head.lock().unwrap().clone())
        }
        async fn rules_files(&self, head: &str) -> anyhow::Result<(String, Vec<(String, String)>)> {
            Ok(match head {
                H1 => (
                    "t1".into(),
                    rules("version: 2\ngrants:\n  \"@rh\": write\n"),
                ),
                H2 => (
                    "t2".into(),
                    rules("version: 2\ninherit: false\ngrants:\n  etienne: admin\n"),
                ),
                HBAD => ("tb".into(), rules("version: 2\nnope: 1\n")),
                _ => anyhow::bail!("inconnu"),
            })
        }
    }

    /// Identifiant de la vue servie par le faux josh pour (commit, filtre).
    fn view_id(head: &str, filter: &str) -> String {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&(head, filter), &mut h);
        format!("{:040x}", std::hash::Hasher::finish(&h))
    }

    type Seen = Arc<Mutex<Vec<String>>>;

    /// Faux josh : annonce v0 d'une adresse épinglée (avec une étiquette et une autre branche
    /// en plus), et pour une demande d'objets renvoie la liste des `want` et l'adresse.
    async fn fake_josh(unsafe_caps: bool) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let s2 = seen.clone();
        let app = axum::Router::new().fallback(move |req: Request<Body>| {
            let seen = s2.clone();
            async move {
                let path = req.uri().path().to_string();
                seen.lock()
                    .unwrap()
                    .push(format!("{} {}", req.method(), path));
                let (repo_pin, rest) = path.split_once(".git/").unwrap();
                let at = repo_pin.split_once('@').unwrap().1;
                let (head, filter) = at.split_at(40);
                let filter = filter.trim_end_matches(".git");
                let v = view_id(head, filter);
                if rest == "info/refs" {
                    let extra = if unsafe_caps {
                        " allow-tip-sha1-in-want"
                    } else {
                        ""
                    };
                    let mut b = Vec::new();
                    push_data(&mut b, b"# service=git-upload-pack\n");
                    push_flush(&mut b);
                    push_data(
                        &mut b,
                        format!("{v} HEAD\0{CAPS}{extra} symref=HEAD:refs/heads/_{head}\n")
                            .as_bytes(),
                    );
                    push_data(&mut b, format!("{v} refs/heads/_{head}\n").as_bytes());
                    push_data(&mut b, format!("{v} refs/tags/v1\n").as_bytes());
                    push_flush(&mut b);
                    Response::new(Body::from(b))
                } else {
                    let body = axum::body::to_bytes(req.into_body(), 1 << 20)
                        .await
                        .unwrap();
                    let wants = match pktline::parse_upload_request(&body).unwrap() {
                        UploadRequest::V0 { wants } => wants.join(","),
                        UploadRequest::V2 => "v2".into(),
                    };
                    Response::new(Body::from(format!(
                        "pin={head} filter={filter} wants={wants}"
                    )))
                }
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    async fn gateway(unsafe_caps: bool) -> (Arc<App<Src>>, Seen) {
        let (josh, seen) = fake_josh(unsafe_caps).await;
        let cfg = Config {
            listen: "127.0.0.1:0".parse().unwrap(),
            josh_url: josh,
            repo: "private/depot".into(),
            branch: "main".into(),
            state_dir: "/nonexistent".into(),
            upstream_auth: None,
            max_file_bytes: crate::config::DEFAULT_MAX_FILE_BYTES,
            max_push_bytes: crate::config::DEFAULT_MAX_PUSH_BYTES,
            limits: Default::default(),
            public_url: None,
            josh_local_dir: None,
        };
        let store = AclStore::with_source(Src {
            head: Mutex::new(H1.into()),
        });
        let app = Arc::new(App::new(cfg, store, reqwest::Client::new(), Provider::Dev));
        (app, seen)
    }

    fn basic(user: &str) -> String {
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:x"))
        )
    }

    async fn call(app: &Arc<App<Src>>, req: Request<Body>) -> (StatusCode, Vec<u8>) {
        let r = handle_with(app.clone(), req).await;
        let st = r.status();
        (
            st,
            axum::body::to_bytes(r.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
    }

    async fn info_refs(app: &Arc<App<Src>>, user: &str) -> (StatusCode, Vec<u8>) {
        call(
            app,
            Request::get("/private/depot.git/info/refs?service=git-upload-pack")
                .header("authorization", basic(user))
                .header("git-protocol", "version=2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn upload_req(
        app: &Arc<App<Src>>,
        user: &str,
        want: &str,
        gzip: bool,
    ) -> (StatusCode, String) {
        let mut b = Vec::new();
        push_data(&mut b, format!("want {want} side-band-64k\n").as_bytes());
        push_flush(&mut b);
        push_data(&mut b, b"done\n");
        let mut req = Request::post("/private/depot.git/git-upload-pack")
            .header("authorization", basic(user))
            .header("content-type", "application/x-git-upload-pack-request");
        if gzip {
            use std::io::Write;
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(&b).unwrap();
            b = e.finish().unwrap();
            req = req.header("content-encoding", "gzip");
        }
        let (st, body) = call(app, req.body(Body::from(b)).unwrap()).await;
        (st, String::from_utf8_lossy(&body).into_owned())
    }

    fn adv_refs(body: &[u8]) -> Vec<String> {
        pktline::parse(body)
            .unwrap()
            .into_iter()
            .filter_map(|p| match p {
                pktline::Pkt::Data(d) => {
                    let s = String::from_utf8_lossy(d).into_owned();
                    let s = s.split('\0').next().unwrap().trim_end().to_string();
                    s.split_once(' ').map(|(_, n)| n.to_string())
                }
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn protected_resource_dev_is_404() {
        let (app, _) = gateway(false).await;
        let (st, _) = call(
            &app,
            Request::get(PROTECTED_RESOURCE_PATH)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn overlong_uri_is_414() {
        let (app, _) = gateway(false).await;
        let uri = format!("/private/depot.git/info/refs?service={}", "a".repeat(9000));
        let (st, _) = call(&app, Request::get(uri).body(Body::empty()).unwrap()).await;
        assert_eq!(st, StatusCode::URI_TOO_LONG);
    }

    #[tokio::test]
    async fn protected_resource_oidc_announces_issuer_and_cli_client() {
        let (dev, _) = gateway(false).await;
        let oidc = crate::identity::Oidc::new(crate::identity::OidcConfig {
            issuer: "https://clerk.acme.test".into(),
            audiences: vec!["gfct-cli".into()],
            org_domain: Some("acme.test".into()),
            org_id: None,
            cli_client_id: Some("gfct-cli".into()),
            cli_client_secret: None,
            max_lifetime: crate::identity::DEFAULT_MAX_LIFETIME,
            allow_multi_org: false,
        })
        .unwrap();
        // Sans PUBLIC_URL : jamais d'adresse tirée de l'en-tête Host (SEC-13).
        let unset = Arc::new(App::new(
            dev.cfg.clone(),
            AclStore::with_source(Src {
                head: Mutex::new(H1.into()),
            }),
            reqwest::Client::new(),
            Provider::Oidc(Box::new(
                crate::identity::Oidc::new(oidc.cfg_for_tests()).unwrap(),
            )),
        ));
        let (st, body) = call(
            &unset,
            Request::get(PROTECTED_RESOURCE_PATH)
                .header("host", "evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert!(!String::from_utf8_lossy(&body).contains("evil.example"));
        let mut cfg = dev.cfg.clone();
        cfg.public_url = Some("https://git.acme.test".into());
        let app = Arc::new(App::new(
            cfg,
            AclStore::with_source(Src {
                head: Mutex::new(H1.into()),
            }),
            reqwest::Client::new(),
            Provider::Oidc(Box::new(oidc)),
        ));
        let (st, body) = call(
            &app,
            Request::get(PROTECTED_RESOURCE_PATH)
                .header("host", "evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let doc: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["resource"], "https://git.acme.test");
        assert!(doc.get("bearer_methods_supported").is_none());
        assert_eq!(doc["authorization_servers"][0], "https://clerk.acme.test");
        assert_eq!(doc["gitfacet_cli_client_id"], "gfct-cli");
        assert!(doc.get("gitfacet_cli_client_secret").is_none());
    }

    #[tokio::test]
    async fn same_commit_for_rules_and_content_and_single_branch() {
        let (app, seen) = gateway(false).await;
        // Avant toute vérification de josh : aucune demande d'objets relayée.
        assert_eq!(
            upload_req(&app, "claire", H1, false).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        check_josh(&app).await.unwrap();

        let (st, body) = info_refs(&app, "claire").await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            adv_refs(&body),
            vec!["service=git-upload-pack", "HEAD", "refs/heads/main"]
        );
        let s = String::from_utf8_lossy(&body);
        assert!(
            s.contains("symref=HEAD:refs/heads/main")
                && !s.contains("_1111")
                && !s.contains("tags")
        );
        // Annonce et règles lues au même commit H1 (claire lit rh/ à H1).
        let f1 = app
            .store
            .rules_at(H1)
            .await
            .unwrap()
            .compile("claire")
            .unwrap()
            .unwrap();
        let tip1 = view_id(H1, &f1);
        assert!(s.contains(&tip1));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .any(|u| u.contains(&format!("depot.git@{H1}{f1}.git/info/refs"))));

        // main avance (H2 ferme rh/ à claire) entre l'annonce et la demande d'objets :
        // la demande du tip annoncé est servie à H1, avec les règles de H1.
        *app.store.source.head.lock().unwrap() = H2.into();
        let (st, out) = upload_req(&app, "claire", &tip1, true).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(out, format!("pin={H1} filter={f1} wants={tip1}"));

        // Une demande qui ne correspond à aucune annonce part à la tête actuelle H2, avec les
        // règles de H2 : jamais le filtre de H1 sur le contenu de H2.
        let f2 = app
            .store
            .rules_at(H2)
            .await
            .unwrap()
            .compile("claire")
            .unwrap()
            .unwrap();
        assert_ne!(f1, f2);
        let tip2 = view_id(H2, &f2);
        let (st, out) = upload_req(&app, "claire", &tip2, false).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(out, format!("pin={H2} filter={f2} wants={tip2}"));

        // Un identifiant qui n'est pas la pointe annoncée (commit non filtré, objet caché) est
        // refusé : josh servirait tout objet atteignable depuis ses références internes.
        let (st, _) = upload_req(&app, "claire", H2, false).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // L'annonce faite à claire ne sert pas à une autre identité : table rangée par identité.
        let (st, _) = upload_req(&app, "etienne", &tip1, false).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Nouvelle annonce : elle suit H2.
        let (_, body) = info_refs(&app, "claire").await;
        assert!(String::from_utf8_lossy(&body).contains(&view_id(H2, &f2)));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .all(|u| u.contains("depot.git@")));
    }

    #[tokio::test]
    async fn invalid_rules_at_head_give_503_to_everyone_then_recover() {
        let (app, _) = gateway(false).await;
        check_josh(&app).await.unwrap();
        let ready = || async {
            call(&app, Request::get("/ready").body(Body::empty()).unwrap())
                .await
                .0
        };
        assert_eq!(ready().await, StatusCode::OK);
        assert_eq!(info_refs(&app, "claire").await.0, StatusCode::OK);
        *app.store.source.head.lock().unwrap() = HBAD.into();
        for who in ["claire", "etienne", "mallory"] {
            assert_eq!(
                info_refs(&app, who).await.0,
                StatusCode::SERVICE_UNAVAILABLE,
                "{who}"
            );
        }
        assert_eq!(
            upload_req(&app, "etienne", HBAD, false).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(ready().await, StatusCode::SERVICE_UNAVAILABLE);
        *app.store.source.head.lock().unwrap() = H2.into();
        assert_eq!(ready().await, StatusCode::OK);
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn unhardened_josh_is_refused() {
        let (app, _) = gateway(true).await;
        assert!(matches!(
            check_josh(&app).await,
            Err(PktError::NotHardened(_))
        ));
        assert_eq!(
            info_refs(&app, "etienne").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            upload_req(&app, "etienne", H1, false).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let r = call(&app, Request::get("/ready").body(Body::empty()).unwrap())
            .await
            .0;
        assert_eq!(r, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn v2_command_is_refused() {
        let (app, seen) = gateway(false).await;
        check_josh(&app).await.unwrap();
        let n = seen.lock().unwrap().len();
        let mut b = Vec::new();
        push_data(&mut b, b"command=ls-refs\n");
        b.extend_from_slice(b"0001");
        push_data(&mut b, b"ref-prefix refs/tags/\n");
        push_flush(&mut b);
        let (st, _) = call(
            &app,
            Request::post("/private/depot.git/git-upload-pack")
                .header("authorization", basic("etienne"))
                .header("git-protocol", "version=2")
                .body(Body::from(b))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(seen.lock().unwrap().len(), n);
    }

    #[test]
    fn announced_table_is_per_identity_and_bounded_in_time() {
        let cfg = Config {
            listen: "127.0.0.1:0".parse().unwrap(),
            josh_url: "http://x".into(),
            repo: "r".into(),
            branch: "main".into(),
            state_dir: "/x".into(),
            upstream_auth: None,
            max_file_bytes: crate::config::DEFAULT_MAX_FILE_BYTES,
            max_push_bytes: crate::config::DEFAULT_MAX_PUSH_BYTES,
            limits: Default::default(),
            public_url: None,
            josh_local_dir: None,
        };
        let app = App::new(
            cfg,
            AclStore::with_source(Src {
                head: Mutex::new(H1.into()),
            }),
            reqwest::Client::new(),
            Provider::Dev,
        );
        app.remember("claire", "aa", H1);
        assert_eq!(
            app.announced_head("claire", &["aa".into()]).as_deref(),
            Some(H1)
        );
        assert_eq!(app.announced_head("bob", &["aa".into()]), None);
        app.announced.lock().unwrap().insert(
            ("claire".into(), "old".into()),
            (
                H1.into(),
                Instant::now() - ANNOUNCE_RETENTION - Duration::from_secs(1),
            ),
        );
        assert_eq!(app.announced_head("claire", &["old".into()]), None);
    }
}
