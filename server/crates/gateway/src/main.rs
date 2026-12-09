//! git-acl : passerelle Git Smart HTTP devant josh-proxy (fetch filtré et push contrôlé par
//! utilisateur).
//! Voir docs/plan-passerelle-fetch.md et server/README.md.

mod acl_store;
mod config;
mod gitcmd;
mod identity;
mod limits;
mod pktline;
mod proxy;
mod push;
mod secret;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let mut cfg = config::Config::from_env()?;
    let identity_cfg = identity::ProviderConfig::from_env()?;
    match &identity_cfg {
        identity::ProviderConfig::Dev => {
            // SEC-19 : sans vérification d'identité, seule une écoute locale est admise.
            if !cfg.listen.ip().is_loopback()
                && std::env::var("GITACL_DEV_ALLOW_REMOTE").as_deref() != Ok("1")
            {
                anyhow::bail!(
                    "configuration invalide : IDENTITY_PROVIDER=dev écoute sur {} ; seule une adresse \
                     de boucle locale est admise (GITACL_DEV_ALLOW_REMOTE=1 pour un banc en conteneur)",
                    cfg.listen
                );
            }
            // Bancs de développement : pas de limite de débit des pushs sauf demande explicite.
            if std::env::var_os("GITACL_PUSHES_PER_MINUTE").is_none() {
                cfg.limits.pushes_per_minute = usize::MAX;
            }
        }
        identity::ProviderConfig::Oidc(_) => {
            if cfg.public_url.is_none() {
                anyhow::bail!(
                    "configuration invalide : PUBLIC_URL est obligatoire avec IDENTITY_PROVIDER=oidc"
                );
            }
        }
    }
    let identity = identity::Provider::new(identity_cfg).await?;
    if let identity::Provider::Dev = identity {
        tracing::warn!(
            "IDENTITY_PROVIDER=dev : l'identité est le nom d'utilisateur HTTP Basic, sans vérification. Jamais en production."
        );
    }
    cfg.prepare_state_dir()?;
    gitcmd::set_timeout(cfg.limits.git_timeout_secs);
    // Appels à josh : délais bornés, aucune redirection suivie (SEC-05, SEC-20).
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(cfg.limits.upstream_timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let source = acl_store::JoshSource::new(&cfg, http.clone()).await?;
    let store = acl_store::AclStore::with_source(source);

    let listen = cfg.listen;
    let app = Arc::new(proxy::App::new(cfg, store, http, identity));

    // Contrôle du durcissement de josh : tant qu'il n'est pas fait, aucune demande d'objets
    // n'est relayée et /ready répond 503. Un josh non durci arrête la passerelle.
    let probe = app.clone();
    tokio::spawn(async move {
        let mut warned = false;
        loop {
            match proxy::check_josh(&probe).await {
                Ok(()) => {
                    tracing::info!("josh-proxy durci : vérifié");
                    return;
                }
                Err(e @ pktline::PktError::NotHardened(_)) => {
                    tracing::error!("{e} ; la passerelle refuse de démarrer");
                    std::process::exit(2);
                }
                Err(e) => {
                    if !warned {
                        tracing::warn!(
                            "josh pas encore vérifié (nouvel essai chaque seconde) : {e}"
                        );
                        warned = true;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });

    // Requêtes en cours bornées (SEC-05) ; `/healthz` reste hors limite pour la sonde de vie.
    let limited = axum::Router::new()
        .fallback(proxy::handle)
        .layer(tower::limit::GlobalConcurrencyLimitLayer::new(
            app.cfg.limits.max_connections,
        ))
        .with_state(app.clone());
    let router = axum::Router::new()
        .route(
            "/healthz",
            axum::routing::get(|| async {
                (
                    [(axum::http::header::CACHE_CONTROL, "no-store, private")],
                    "ok\n",
                )
            }),
        )
        .merge(limited);

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!(%listen, repo = %app.cfg.repo, branch = %app.cfg.branch, josh = %app.cfg.josh_url, identity = app.identity.name(), "git-acl prêt");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

/// Arrêt propre sur SIGTERM (conteneur) ou SIGINT (terminal).
async fn shutdown() {
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term => {}
    }
    tracing::info!("arrêt demandé : fin des requêtes en cours");
}
