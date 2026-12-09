//! git-acl : passerelle Git Smart HTTP devant josh-proxy (fetch filtré par utilisateur).
//! Voir docs/plan-passerelle-fetch.md.

mod acl_store;
mod config;
mod proxy;

use std::sync::Arc;

use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cfg = config::Config::from_env()?;
    tracing::warn!(
        "MVP : l'identité est le nom d'utilisateur de Authorization: Basic, sans vérification du mot de passe"
    );
    let store = acl_store::AclStore::new(&cfg).await?;
    if let Err(e) = store.current().await {
        tracing::warn!("règles pas encore chargées (nouvel essai à la prochaine requête) : {e:#}");
    }

    let listen = cfg.listen;
    let app = Arc::new(proxy::App {
        cfg,
        store,
        http: reqwest::Client::new(),
    });
    let router = axum::Router::new()
        .fallback(proxy::handle)
        .with_state(app.clone());

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!(%listen, repo = %app.cfg.repo, josh = %app.cfg.josh_url, "git-acl prêt");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
