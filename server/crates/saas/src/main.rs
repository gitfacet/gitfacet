//! `gitfacet-saas`: multi-tenant SaaS image binary (plan §3.4). Wires
//! `ControlPlaneResolver` (repositories and tokens from the `web` control plane), multi-org
//! OIDC identity (or `identity-dev` with the matching Cargo feature, hermetic test suite only),
//! `JoshPolicy`, and `JoshPool`, then calls [`gitacl_gateway::serve`].

use anyhow::{bail, Result};
use gitacl_core::{
    AclStore, IdentityProvider, MaintenanceConfig, PackMaintenance, ProtectedResourceMetadata,
    Verdict,
};
use gitacl_gateway::{http_client, serve, Gateway, GatewayConfig};
use gitacl_josh_pool::JoshPool;
use gitacl_policy_josh::JoshPolicy;
use gitacl_reference_repository::{reference_root, upstream_base, ReferenceGitService};
use gitacl_tenant_saas::ControlPlaneResolver;

/// Startup error when `OIDC_ORG_ID` is set.
const ORG_ID_REFUSED: &str = "invalid configuration: OIDC_ORG_ID must remain empty in the SaaS \
     image (organization membership is checked per repository by the web control plane)";

/// Identity selected by `IDENTITY_PROVIDER` (`oidc` by default).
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

/// Environment variable set and non-empty.
fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Checks performed before reading any other config: identity module present in this binary,
/// `OIDC_ORG_ID` unset.
fn check_startup(get: impl Fn(&str) -> Option<String>) -> Result<Provider> {
    let provider = match get("IDENTITY_PROVIDER").as_deref().map(str::trim) {
        None | Some("oidc") => Provider::Oidc,
        Some("dev") => {
            if !cfg!(feature = "identity-dev") {
                bail!("module not included in this image: identity-dev");
            }
            Provider::Dev
        }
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
            use gitacl_identity_dev::Dev;
            Dev::check_env(var)?;
            // SEC-19: without identity verification, only loopback listening is allowed.
            Dev::check_listen(
                cfg.listen,
                std::env::var("GITACL_DEV_ALLOW_REMOTE").as_deref() == Ok("1"),
            )?;
            if std::env::var_os("GITACL_PUSHES_PER_MINUTE").is_none() {
                cfg.limits.pushes_per_minute = usize::MAX;
            }
            tracing::warn!(
                "IDENTITY_PROVIDER=dev: identity is the HTTP Basic username, unverified. \
                 Hermetic test suite only, never use in production."
            );
            Ok(AnyIdentity::Dev(Dev::new()))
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
    let tenants = ControlPlaneResolver::from_env()?;
    let identity = identity_from_env(provider, &mut cfg).await?;

    let http = http_client(&cfg)?;
    let maintenance = PackMaintenance::new(MaintenanceConfig::from_env()?);
    let reference = reference_root(var, &cfg.state_dir);
    let reference_git = ReferenceGitService::bind_with_upstream_and_root(
        cfg.reference.git_port,
        Some(upstream_base(var)?),
        reference.clone(),
    )
    .await?;
    let mut pool_cfg = gitacl_josh_pool::PoolConfig::from_env()?;
    pool_cfg.remote = reference_git.base_url();
    pool_cfg.require_auth = true;
    let josh = JoshPool::from_config(pool_cfg, maintenance)?;
    let mut policy = AclStore::with_source(JoshPolicy::with_reference_root_and_service(
        cfg.state_dir.clone(),
        http.clone(),
        reference,
        cfg.reference,
        Some(reference_git.clone()),
    ));
    policy.limits.loading_wait = cfg.reference.rules_fail;
    let internal_api_secret = tenants.config().secret.clone();
    tracing::info!(
        control = %tenants.config().control_url,
        identity = identity.name(),
        max_workers = josh.config().max_workers,
        "SaaS modules wired"
    );
    serve(Gateway {
        cfg,
        tenants,
        identity,
        policy,
        josh,
        http,
        telemetry: gitacl_gateway::Telemetry::from_env(),
        reference_git: Some(reference_git),
        internal_api_secret: Some(internal_api_secret),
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
        assert!(check_startup(lookup(&[("IDENTITY_PROVIDER", "other")])).is_err());
    }

    #[test]
    fn org_id_is_refused() {
        let e = check_startup(lookup(&[("OIDC_ORG_ID", "org_123")]))
            .unwrap_err()
            .to_string();
        assert!(e.contains("OIDC_ORG_ID") && e.contains("empty"), "{e}");
    }

    #[test]
    fn dev_needs_its_feature() {
        let r = check_startup(lookup(&[("IDENTITY_PROVIDER", "dev")]));
        if cfg!(feature = "identity-dev") {
            assert_eq!(r.unwrap(), Provider::Dev);
        } else {
            let e = r.unwrap_err().to_string();
            assert_eq!(e, "module not included in this image: identity-dev");
        }
    }
}
