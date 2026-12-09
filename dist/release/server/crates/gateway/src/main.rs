//! git-acl : passerelle Git Smart HTTP devant josh-proxy (fetch filtré et push contrôlé par
//! utilisateur).
//! Voir docs/plan-passerelle-fetch.md et server/README.md.

mod acl_store;
mod config;
mod identity;
mod pktline;
mod proxy;
mod push;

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

    let cfg = config::Config::from_env()?;
    let identity = identity::Provider::new(identity::ProviderConfig::from_env()?).await?;
    if let identity::Provider::Dev = identity {
        tracing::warn!(
            "IDENTITY_PROVIDER=dev : l'identité est le nom d'utilisateur HTTP Basic, sans vérification. Jamais en production."
        );
    }
    let http = reqwest::Client::new();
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

    let router = axum::Router::new()
        .fallback(proxy::handle)
        .with_state(app.clone());

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!(%listen, repo = %app.cfg.repo, branch = %app.cfg.branch, josh = %app.cfg.josh_url, identity = app.identity.name(), "git-acl prêt");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
