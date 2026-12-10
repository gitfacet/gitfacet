//! `gitfacet-saas` : binaire de l'image SaaS multi-locataire (plan §3.4). Assemble
//! `ClerkSaasResolver` (dépôts et jetons par le plan de contrôle `web`), l'identité OIDC
//! multi-organisation (ou `identity-dev` avec la fonctionnalité du même nom, banc hermétique
//! seulement), `JoshPolicy` et `JoshPool`, puis appelle [`gitacl_gateway::serve`].

use anyhow::{bail, Result};
use gitacl_core::{
    AclStore, IdentityProvider, MaintenanceConfig, PackMaintenance, ProtectedResourceMetadata,
    Verdict,
};
use gitacl_gateway::{http_client, serve, Gateway, GatewayConfig};
use gitacl_josh_pool::JoshPool;
use gitacl_policy_josh::JoshPolicy;
use gitacl_tenant_saas::ClerkSaasResolver;

/// Message d'arrêt quand `OIDC_ORG_ID` est posé.
const ORG_ID_REFUSED: &str = "configuration invalide : OIDC_ORG_ID doit rester vide dans l'image \
     SaaS (l'appartenance à l'organisation est vérifiée par dépôt, par le plan de contrôle web)";

/// Identité choisie par `IDENTITY_PROVIDER` (`oidc` par défaut).
enum AnyIdentity {
    #[cfg(feature = "identity-dev")]
    Dev(gitacl_identity_dev::Dev),
    Oidc(Box<gitacl_identity_oidc::Oidc>),
}

impl IdentityProvider for AnyIdentity {
    fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "identity-dev")]
            AnyIdentity::Dev(d) => d.name(),
            AnyIdentity::Oidc(o) => o.name(),
        }
    }

    async fn identify(&self, basic_user: &str, secret: &str) -> Verdict {
        match self {
            #[cfg(feature = "identity-dev")]
            AnyIdentity::Dev(d) => d.identify(basic_user, secret).await,
            AnyIdentity::Oidc(o) => o.identify(basic_user, secret).await,
        }
    }

    async fn is_ready(&self) -> bool {
        match self {
            #[cfg(feature = "identity-dev")]
            AnyIdentity::Dev(d) => d.is_ready().await,
            AnyIdentity::Oidc(o) => o.is_ready().await,
        }
    }

    fn discovery(&self, public_origin: &str) -> Option<ProtectedResourceMetadata> {
        match self {
            #[cfg(feature = "identity-dev")]
            AnyIdentity::Dev(d) => d.discovery(public_origin),
            AnyIdentity::Oidc(o) => o.discovery(public_origin),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Oidc,
    Dev,
}

/// Variable posée et non vide.
fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Contrôles faits avant toute autre lecture de configuration : module d'identité présent dans
/// le binaire, `OIDC_ORG_ID` vide.
fn check_startup(get: impl Fn(&str) -> Option<String>) -> Result<Provider> {
    let provider = match get("IDENTITY_PROVIDER").as_deref().map(str::trim) {
        None | Some("oidc") => Provider::Oidc,
        Some("dev") => {
            if !cfg!(feature = "identity-dev") {
                bail!("module absent de cette image : identity-dev");
            }
            Provider::Dev
        }
        Some(_) => bail!("configuration invalide : IDENTITY_PROVIDER doit valoir oidc ou dev"),
    };
    if get("OIDC_ORG_ID").is_some() {
        bail!(ORG_ID_REFUSED);
    }
    Ok(provider)
}

async fn identity_from_env(provider: Provider, cfg: &mut GatewayConfig) -> Result<AnyIdentity> {
    match provider {
        Provider::Oidc => {
            let oidc = gitacl_identity_oidc::Oidc::from_env_multi_org()?;
            oidc.preload().await?;
            Ok(AnyIdentity::Oidc(Box::new(oidc)))
        }
        #[cfg(feature = "identity-dev")]
        Provider::Dev => {
            use gitacl_identity_dev::Dev;
            Dev::check_env(var)?;
            // SEC-19 : sans vérification d'identité, seule une écoute locale est admise.
            Dev::check_listen(
                cfg.listen,
                std::env::var("GITACL_DEV_ALLOW_REMOTE").as_deref() == Ok("1"),
            )?;
            if std::env::var_os("GITACL_PUSHES_PER_MINUTE").is_none() {
                cfg.limits.pushes_per_minute = usize::MAX;
            }
            tracing::warn!(
                "IDENTITY_PROVIDER=dev : l'identité est le nom d'utilisateur HTTP Basic, sans \
                 vérification. Banc hermétique seulement, jamais en production."
            );
            Ok(AnyIdentity::Dev(Dev::new()))
        }
        #[cfg(not(feature = "identity-dev"))]
        Provider::Dev => {
            let _ = cfg;
            bail!("module absent de cette image : identity-dev")
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let provider = check_startup(var)?;
    let mut cfg = GatewayConfig::from_env()?;
    let tenants = ClerkSaasResolver::from_env()?;
    let identity = identity_from_env(provider, &mut cfg).await?;

    let http = http_client(&cfg)?;
    let maintenance = PackMaintenance::new(MaintenanceConfig::from_env()?);
    let josh = JoshPool::from_env(maintenance)?;
    let policy = AclStore::with_source(JoshPolicy::new(cfg.state_dir.clone(), http.clone()));
    tracing::info!(
        control = %tenants.config().control_url,
        identity = identity.name(),
        max_workers = josh.config().max_workers,
        "modules SaaS assemblés"
    );
    serve(Gateway {
        cfg,
        tenants,
        identity,
        policy,
        josh,
        http,
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |n| {
            vars.iter()
                .find(|(k, v)| *k == n && !v.is_empty())
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn default_provider_is_oidc() {
        assert_eq!(check_startup(lookup(&[])).unwrap(), Provider::Oidc);
        assert_eq!(
            check_startup(lookup(&[
                ("IDENTITY_PROVIDER", "oidc"),
                ("OIDC_ORG_ID", "")
            ]))
            .unwrap(),
            Provider::Oidc
        );
        assert!(check_startup(lookup(&[("IDENTITY_PROVIDER", "autre")])).is_err());
    }

    #[test]
    fn org_id_is_refused() {
        let e = check_startup(lookup(&[("OIDC_ORG_ID", "org_123")]))
            .unwrap_err()
            .to_string();
        assert!(e.contains("OIDC_ORG_ID") && e.contains("vide"), "{e}");
    }

    #[test]
    fn dev_needs_its_feature() {
        let r = check_startup(lookup(&[("IDENTITY_PROVIDER", "dev")]));
        if cfg!(feature = "identity-dev") {
            assert_eq!(r.unwrap(), Provider::Dev);
        } else {
            let e = r.unwrap_err().to_string();
            assert_eq!(e, "module absent de cette image : identity-dev");
        }
    }
}
