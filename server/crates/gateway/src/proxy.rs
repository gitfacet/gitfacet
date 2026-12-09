//! Routage Git Smart HTTP : authentifie, compile le filtre, relaie vers Josh.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, Method, Request, Response, StatusCode};
use base64::Engine;

use crate::acl_store::AclStore;
use crate::config::Config;

pub struct App {
    pub cfg: Config,
    pub store: AclStore,
    pub http: reqwest::Client,
}

/// En-têtes du client transmis à Josh. `Authorization` n'en fait jamais partie.
const REQUEST_HEADERS: &[&str] = &[
    "content-type",
    "content-encoding",
    "accept",
    "accept-encoding",
    "git-protocol",
    "user-agent",
];
/// En-têtes de Josh renvoyés au client.
const RESPONSE_HEADERS: &[&str] = &[
    "content-type",
    "content-encoding",
    "cache-control",
    "expires",
    "pragma",
];

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// `GET …/info/refs?service=git-upload-pack` ou `POST …/git-upload-pack`.
    Fetch {
        rest: &'static str,
    },
    /// Tout ce qui écrit : refusé tant que le push n'est pas implémenté.
    Push,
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
    let service = query.and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("service=")));
    match (method, rest, service) {
        (&Method::GET, "info/refs", Some("git-upload-pack")) => Route::Fetch { rest: "info/refs" },
        (&Method::POST, "git-upload-pack", _) => Route::Fetch {
            rest: "git-upload-pack",
        },
        (&Method::GET, "info/refs", Some("git-receive-pack"))
        | (&Method::POST, "git-receive-pack", _) => Route::Push,
        _ => Route::NotFound,
    }
}

/// Identité = nom d'utilisateur de `Authorization: Basic`. Le mot de passe est ignoré (MVP).
pub fn basic_user(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, b64) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let raw = String::from_utf8(raw).ok()?;
    let user = raw.split_once(':').map_or(raw.as_str(), |(u, _)| u);
    acl::is_valid_name(user).then(|| user.to_string())
}

fn text(status: StatusCode, msg: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(format!("{msg}\n")))
        .unwrap()
}

fn unauthorized() -> Response<Body> {
    let mut r = text(StatusCode::UNAUTHORIZED, "authentification requise");
    r.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        "Basic realm=\"git-acl\"".parse().unwrap(),
    );
    r
}

pub async fn handle(State(app): State<Arc<App>>, req: Request<Body>) -> Response<Body> {
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(str::to_string);

    if path == "/ready" {
        return match app.store.current().await {
            Ok(_) => text(StatusCode::OK, "ok"),
            Err(_) => text(StatusCode::SERVICE_UNAVAILABLE, "règles indisponibles"),
        };
    }

    let rest = match route(&app.cfg.repo, req.method(), &path, query.as_deref()) {
        Route::Fetch { rest } => rest,
        Route::Push => {
            return text(
                StatusCode::FORBIDDEN,
                "git-acl : le push n'est pas encore supporté",
            )
        }
        Route::NotFound => return text(StatusCode::NOT_FOUND, "introuvable"),
    };

    let Some(user) = basic_user(req.headers()) else {
        return unauthorized();
    };

    let acl = match app.store.current().await {
        Ok(acl) => acl,
        Err(e) => {
            tracing::error!("règles indisponibles : {e:#}");
            return text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl : règles d'accès indisponibles",
            );
        }
    };
    let filter = match acl.compile(&user) {
        Ok(Some(f)) => f,
        Ok(None) => {
            tracing::info!(%user, "aucun accès");
            return text(StatusCode::FORBIDDEN, "git-acl : aucun accès à ce dépôt");
        }
        Err(e) => {
            tracing::error!(%user, "compilation du filtre impossible : {e}");
            return text(
                StatusCode::INTERNAL_SERVER_ERROR,
                "git-acl : règles non compilables",
            );
        }
    };

    let mut url = format!("{}/{rest}", app.cfg.josh_repo_url(&filter));
    if let Some(q) = &query {
        url.push('?');
        url.push_str(q);
    }
    tracing::info!(%user, %filter, %rest, "fetch");

    match forward(&app, req, &url).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(%user, "josh-proxy injoignable : {e:#}");
            text(
                StatusCode::BAD_GATEWAY,
                "git-acl : serveur Git indisponible",
            )
        }
    }
}

async fn forward(app: &App, req: Request<Body>, url: &str) -> anyhow::Result<Response<Body>> {
    let (parts, body) = req.into_parts();
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())?;
    let mut out = app.http.request(method, url);
    for name in REQUEST_HEADERS {
        for v in parts.headers.get_all(*name) {
            out = out.header(*name, v.as_bytes());
        }
    }
    if let Some(auth) = &app.cfg.upstream_auth {
        out = out.header("authorization", auth.as_str());
    }
    if parts.method == Method::POST {
        out = out.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }

    let resp = out.send().await?;
    let mut builder = Response::builder().status(resp.status().as_u16());
    for name in RESPONSE_HEADERS {
        for v in resp.headers().get_all(*name) {
            builder = builder.header(HeaderName::from_static(name), v.as_bytes());
        }
    }
    Ok(builder.body(Body::from_stream(resp.bytes_stream()))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: &str = "etdej/git-acl-demo";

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
            Route::Fetch { rest: "info/refs" }
        );
        assert_eq!(
            route(R, &post, "/etdej/git-acl-demo.git/git-upload-pack", None),
            Route::Fetch {
                rest: "git-upload-pack"
            }
        );
        assert_eq!(
            route(
                R,
                &get,
                "/etdej/git-acl-demo.git/info/refs",
                Some("service=git-receive-pack")
            ),
            Route::Push
        );
        assert_eq!(
            route(R, &post, "/etdej/git-acl-demo.git/git-receive-pack", None),
            Route::Push
        );
        // Filtre forgé par le client : refusé.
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
    fn basic_auth_username() {
        let enc = |s: &str| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(s)
            )
        };
        assert_eq!(
            basic_user(&auth(&enc("claire:x"))).as_deref(),
            Some("claire")
        );
        assert_eq!(basic_user(&auth(&enc("claire"))).as_deref(), Some("claire"));
        assert_eq!(basic_user(&auth(&enc("@rh:x"))), None);
        assert_eq!(basic_user(&auth(&enc(":x"))), None);
        assert_eq!(basic_user(&auth("Bearer abc")), None);
        assert_eq!(basic_user(&HeaderMap::new()), None);
    }
}
