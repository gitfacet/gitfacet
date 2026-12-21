//! SaaS gateway binary using the native FacetEngine.

use anyhow::{bail, Result};
use gitacl_core::{AclStore, IdentityProvider, ProtectedResourceMetadata, Secret, Verdict};
use gitacl_gateway::{serve, Gateway, GatewayConfig, Telemetry};
use gitacl_tenant_saas::{ControlPlaneResolver, GitHubAppMinter, SaasConfig};
use gitfacet_engine::{sync::SyncOptions, EngineConfig, FacetEngine};
use std::time::Duration;

const ORG_ID_REFUSED: &str = "invalid configuration: OIDC_ORG_ID must remain empty in the SaaS image (organization membership is checked per repository by the web control plane)";
fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

enum AnyIdentity {
    #[cfg(feature = "identity-dev")]
    Dev(gitacl_identity_dev::Dev),
    Oidc(Box<gitacl_identity_oidc::Oidc>),
}
impl IdentityProvider for AnyIdentity {
    fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.name(),
            Self::Oidc(v) => v.name(),
        }
    }
    async fn identify(&self, user: &str, secret: &str) -> Verdict {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.identify(user, secret).await,
            Self::Oidc(v) => v.identify(user, secret).await,
        }
    }
    async fn is_ready(&self) -> bool {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.is_ready().await,
            Self::Oidc(v) => v.is_ready().await,
        }
    }
    fn discovery(&self, origin: &str) -> Option<ProtectedResourceMetadata> {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.discovery(origin),
            Self::Oidc(v) => v.discovery(origin),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Oidc,
    Dev,
}
fn check_startup(get: impl Fn(&str) -> Option<String>) -> Result<Provider> {
    let provider = match get("IDENTITY_PROVIDER").as_deref().map(str::trim) {
        None | Some("oidc") => Provider::Oidc,
        Some("dev") if cfg!(feature = "identity-dev") => Provider::Dev,
        Some("dev") => bail!("module not included in this image: identity-dev"),
        Some(_) => bail!("invalid configuration: IDENTITY_PROVIDER must be oidc or dev"),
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
            gitacl_identity_dev::Dev::check_env(var)?;
            gitacl_identity_dev::Dev::check_listen(
                cfg.listen,
                std::env::var("GITACL_DEV_ALLOW_REMOTE").as_deref() == Ok("1"),
            )?;
            if std::env::var_os("GITACL_PUSHES_PER_MINUTE").is_none() {
                cfg.limits.pushes_per_minute = usize::MAX;
            }
            Ok(AnyIdentity::Dev(gitacl_identity_dev::Dev::new()))
        }
        #[cfg(not(feature = "identity-dev"))]
        Provider::Dev => {
            let _ = cfg;
            bail!("module not included in this image: identity-dev")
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
    let github_app = GitHubAppMinter::from_lookup(var)?;
    let tenants = ControlPlaneResolver::with_github_app(SaasConfig::from_env()?, github_app)?;
    let identity = identity_from_env(provider, &mut cfg).await?;
    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..Default::default()
    });
    let policy = facets
        .policy_store(
            Some(cfg.upstream_url.clone()),
            SyncOptions {
                allow_local_file_protocol: cfg.upstream_url.starts_with("file://"),
                max_branches: cfg.max_branches,
                timeout: Duration::from_secs(cfg.limits.upstream_timeout_secs),
                ..Default::default()
            },
        )
        .with_max_branches(cfg.max_branches);
    let internal_api_secret = Some(Secret::new(tenants.config().secret.expose()));
    serve(Gateway {
        cfg,
        tenants,
        identity,
        policy: AclStore::with_source(policy),
        facets,
        http: reqwest::Client::new(),
        telemetry: Telemetry::from_env(),
        internal_api_secret,
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            vars.iter()
                .find(|(key, value)| *key == name && !value.is_empty())
                .map(|(_, value)| value.to_string())
        }
    }
    #[test]
    fn default_provider_is_oidc() {
        assert_eq!(check_startup(lookup(&[])).unwrap(), Provider::Oidc);
    }
    #[test]
    fn org_id_is_refused() {
        assert!(check_startup(lookup(&[("OIDC_ORG_ID", "org_123")])).is_err());
    }
    #[test]
    fn dev_needs_its_feature() {
        let result = check_startup(lookup(&[("IDENTITY_PROVIDER", "dev")]));
        if cfg!(feature = "identity-dev") {
            assert_eq!(result.unwrap(), Provider::Dev);
        } else {
            assert!(result.is_err());
        }
    }
}
