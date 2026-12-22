//! OSS gateway binary using the native FacetEngine.

#[cfg(not(any(feature = "identity-dev", feature = "identity-oidc")))]
compile_error!("at least one identity module is required: identity-dev or identity-oidc");
#[cfg(not(any(feature = "upstream-github", feature = "upstream-local-git")))]
compile_error!("at least one upstream module is required: upstream-github or upstream-local-git");

use anyhow::{bail, Result};
use gitacl_core::{
    AclStore, IdentityProvider, ProtectedResourceMetadata, TenantContext, UpstreamAccess,
    UpstreamBackend, Verdict,
};
use gitacl_gateway::{serve, Gateway, GatewayConfig, Telemetry};
use gitacl_tenant_single::SingleTenantResolver;
use gitfacet_engine::{sync::SyncOptions, EngineConfig, FacetEngine};
use std::time::Duration;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

enum AnyIdentity {
    #[cfg(feature = "identity-dev")]
    Dev(gitacl_identity_dev::Dev),
    #[cfg(feature = "identity-oidc")]
    Oidc(Box<gitacl_identity_oidc::Oidc>),
}
impl IdentityProvider for AnyIdentity {
    fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.name(),
            #[cfg(feature = "identity-oidc")]
            Self::Oidc(v) => v.name(),
        }
    }
    async fn identify(&self, user: &str, secret: &str) -> Verdict {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.identify(user, secret).await,
            #[cfg(feature = "identity-oidc")]
            Self::Oidc(v) => v.identify(user, secret).await,
        }
    }
    async fn is_ready(&self) -> bool {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.is_ready().await,
            #[cfg(feature = "identity-oidc")]
            Self::Oidc(v) => v.is_ready().await,
        }
    }
    fn discovery(&self, origin: &str) -> Option<ProtectedResourceMetadata> {
        match self {
            #[cfg(feature = "identity-dev")]
            Self::Dev(v) => v.discovery(origin),
            #[cfg(feature = "identity-oidc")]
            Self::Oidc(v) => v.discovery(origin),
        }
    }
}

enum AnyUpstream {
    #[cfg(feature = "upstream-github")]
    Github(gitacl_upstream_github::GithubToken),
    #[cfg(feature = "upstream-local-git")]
    Local(gitacl_upstream_local_git::LocalGit),
}
impl UpstreamBackend for AnyUpstream {
    fn kind(&self) -> &'static str {
        match self {
            #[cfg(feature = "upstream-github")]
            Self::Github(v) => v.kind(),
            #[cfg(feature = "upstream-local-git")]
            Self::Local(v) => v.kind(),
        }
    }
    async fn access(&self, tenant: &TenantContext) -> Result<UpstreamAccess> {
        match self {
            #[cfg(feature = "upstream-github")]
            Self::Github(v) => v.access(tenant).await,
            #[cfg(feature = "upstream-local-git")]
            Self::Local(v) => v.access(tenant).await,
        }
    }
}

#[allow(clippy::needless_return)]
fn upstream_from_env() -> Result<AnyUpstream> {
    match var("UPSTREAM_BACKEND").as_deref() {
        None | Some("github") => {
            #[cfg(feature = "upstream-github")]
            {
                return Ok(AnyUpstream::Github(
                    gitacl_upstream_github::GithubToken::from_env()?,
                ));
            }
            #[cfg(not(feature = "upstream-github"))]
            {
                bail!("module not included in this image: upstream-github");
            }
        }
        Some("local-git") => {
            #[cfg(feature = "upstream-local-git")]
            {
                return Ok(AnyUpstream::Local(
                    gitacl_upstream_local_git::LocalGit::from_env()?,
                ));
            }
            #[cfg(not(feature = "upstream-local-git"))]
            {
                bail!("module not included in this image: upstream-local-git");
            }
        }
        Some(_) => bail!("invalid configuration: UPSTREAM_BACKEND must be github or local-git"),
    }
}

#[allow(clippy::needless_return)]
async fn identity_from_env(cfg: &mut GatewayConfig) -> Result<AnyIdentity> {
    match var("IDENTITY_PROVIDER").as_deref() {
        None | Some("oidc") => {
            #[cfg(feature = "identity-oidc")]
            {
                let oidc = gitacl_identity_oidc::Oidc::from_env()?;
                oidc.preload().await?;
                return Ok(AnyIdentity::Oidc(Box::new(oidc)));
            }
            #[cfg(not(feature = "identity-oidc"))]
            {
                let _ = cfg;
                bail!("module not included in this image: identity-oidc");
            }
        }
        Some("dev") => {
            #[cfg(feature = "identity-dev")]
            {
                let dev = gitacl_identity_dev::Dev::new();
                gitacl_identity_dev::Dev::check_env(var)?;
                gitacl_identity_dev::Dev::check_listen(
                    cfg.listen,
                    std::env::var("GITACL_DEV_ALLOW_REMOTE").as_deref() == Ok("1"),
                )?;
                if std::env::var_os("GITACL_PUSHES_PER_MINUTE").is_none() {
                    cfg.limits.pushes_per_minute = usize::MAX;
                }
                Ok(AnyIdentity::Dev(dev))
            }
            #[cfg(not(feature = "identity-dev"))]
            {
                let _ = cfg;
                bail!("module not included in this image: identity-dev");
            }
        }
        Some(_) => bail!("invalid configuration: IDENTITY_PROVIDER must be oidc or dev"),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let mut cfg = GatewayConfig::from_env()?;
    let upstream = upstream_from_env()?;
    let tenants = SingleTenantResolver::from_env(upstream)?;
    let identity = identity_from_env(&mut cfg).await?;
    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..Default::default()
    });
    let maintenance_stats = facets.maintenance_stats_handle();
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
    tracing::info!(
        facets = "native",
        identity = identity.name(),
        upstream = tenants.upstream().kind(),
        "modules wired"
    );
    serve(Gateway {
        cfg,
        tenants,
        identity,
        policy: AclStore::with_source(policy),
        facets,
        http: reqwest::Client::new(),
        telemetry: Telemetry::from_env_with_maintenance(maintenance_stats),
        internal_api_secret: None,
    })
    .await
}
