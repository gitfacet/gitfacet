//! `git-acl-gateway`: OSS image binary. Single place that selects the modules:
//! one repository (`tenant-single`), one identity provider (`identity-dev` or `identity-oidc`),
//! one upstream backend (`upstream-github` or `upstream-local-git`), rules read through josh
//! (`policy-josh`), and a managed josh pool ([`JoshPool`]) by default, or a fixed josh ([`StaticJosh`])
//! when `GITACL_JOSH_URL` is set. See docs/architecture-modules.md and server/README.md.

#[cfg(not(any(feature = "identity-dev", feature = "identity-oidc")))]
compile_error!("at least one identity module is required: identity-dev or identity-oidc");
#[cfg(not(any(feature = "upstream-github", feature = "upstream-local-git")))]
compile_error!("at least one upstream module is required: upstream-github or upstream-local-git");

use anyhow::{bail, Result};
use gitacl_core::{
    AclStore, IdentityProvider, JoshError, JoshLease, JoshOp, JoshRuntime, MaintenanceConfig,
    PackMaintenance, ProtectedResourceMetadata, RepoSession, TenantContext, TenantResolver,
    UpstreamAccess, UpstreamBackend, Verdict,
};
use gitacl_gateway::{http_client, serve, Gateway, GatewayConfig, StaticJosh, Telemetry};
use gitacl_policy_josh::JoshPolicy;
use gitacl_reference_repository::{
    reference_root, upstream_base, upstream_repo_url, ReferenceGitService, ReferenceRepository,
};
use gitacl_tenant_single::SingleTenantResolver;
use std::sync::Arc;

#[cfg(feature = "josh-pool")]
use gitacl_josh_pool::{JoshPool, PoolConfig};

/// The OSS image uses one managed josh process by default. An explicitly configured URL keeps
/// the composed mode used by local development and the E2E harnesses.
enum AnyJosh {
    #[cfg(feature = "josh-pool")]
    Pool(JoshPool),
    Static(StaticJosh),
}

impl JoshRuntime for AnyJosh {
    fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "josh-pool")]
            AnyJosh::Pool(pool) => pool.name(),
            AnyJosh::Static(josh) => josh.name(),
        }
    }

    async fn lease(&self, tenant: &TenantContext, op: JoshOp) -> Result<JoshLease, JoshError> {
        match self {
            #[cfg(feature = "josh-pool")]
            AnyJosh::Pool(pool) => pool.lease(tenant, op).await,
            AnyJosh::Static(josh) => josh.lease(tenant, op).await,
        }
    }

    async fn is_ready(&self) -> bool {
        match self {
            #[cfg(feature = "josh-pool")]
            AnyJosh::Pool(pool) => pool.is_ready().await,
            AnyJosh::Static(josh) => josh.is_ready().await,
        }
    }

    async fn shutdown(&self) {
        match self {
            #[cfg(feature = "josh-pool")]
            AnyJosh::Pool(pool) => pool.shutdown().await,
            AnyJosh::Static(josh) => josh.shutdown().await,
        }
    }
}

/// Identity selected by `IDENTITY_PROVIDER` (`oidc` by default, `dev` for test suites).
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
            AnyIdentity::Dev(d) => d.name(),
            #[cfg(feature = "identity-oidc")]
            AnyIdentity::Oidc(o) => o.name(),
        }
    }

    async fn identify(&self, basic_user: &str, secret: &str) -> Verdict {
        match self {
            #[cfg(feature = "identity-dev")]
            AnyIdentity::Dev(d) => d.identify(basic_user, secret).await,
            #[cfg(feature = "identity-oidc")]
            AnyIdentity::Oidc(o) => o.identify(basic_user, secret).await,
        }
    }

    async fn is_ready(&self) -> bool {
        match self {
            #[cfg(feature = "identity-dev")]
            AnyIdentity::Dev(d) => d.is_ready().await,
            #[cfg(feature = "identity-oidc")]
            AnyIdentity::Oidc(o) => o.is_ready().await,
        }
    }

    fn discovery(&self, public_origin: &str) -> Option<ProtectedResourceMetadata> {
        match self {
            #[cfg(feature = "identity-dev")]
            AnyIdentity::Dev(d) => d.discovery(public_origin),
            #[cfg(feature = "identity-oidc")]
            AnyIdentity::Oidc(o) => o.discovery(public_origin),
        }
    }
}

/// Upstream access selected by `UPSTREAM_BACKEND` (`github` by default, `local-git` for tests).
enum AnyUpstream {
    #[cfg(feature = "upstream-github")]
    Github(gitacl_upstream_github::GithubToken),
    #[cfg(feature = "upstream-local-git")]
    LocalGit(gitacl_upstream_local_git::LocalGit),
}

impl AnyUpstream {
    #[cfg(feature = "josh-pool")]
    fn has_token(&self) -> bool {
        match self {
            #[cfg(feature = "upstream-github")]
            AnyUpstream::Github(g) => g.has_token(),
            #[cfg(feature = "upstream-local-git")]
            AnyUpstream::LocalGit(l) => l.has_token(),
        }
    }
}

impl UpstreamBackend for AnyUpstream {
    fn kind(&self) -> &'static str {
        match self {
            #[cfg(feature = "upstream-github")]
            AnyUpstream::Github(g) => g.kind(),
            #[cfg(feature = "upstream-local-git")]
            AnyUpstream::LocalGit(l) => l.kind(),
        }
    }

    async fn access(&self, tenant: &TenantContext) -> Result<UpstreamAccess> {
        match self {
            #[cfg(feature = "upstream-github")]
            AnyUpstream::Github(g) => g.access(tenant).await,
            #[cfg(feature = "upstream-local-git")]
            AnyUpstream::LocalGit(l) => l.access(tenant).await,
        }
    }
}

/// Environment variable set and non-empty.
fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

#[allow(dead_code)] // unused when all modules are compiled in
fn absent(module: &str) -> anyhow::Error {
    anyhow::anyhow!("module not included in this image: {module}")
}

fn upstream_from_env() -> Result<AnyUpstream> {
    match var("UPSTREAM_BACKEND").as_deref() {
        None | Some("github") => {
            #[cfg(feature = "upstream-github")]
            return Ok(AnyUpstream::Github(
                gitacl_upstream_github::GithubToken::from_env()?,
            ));
            #[cfg(not(feature = "upstream-github"))]
            return Err(absent("upstream-github"));
        }
        Some("local-git") => {
            #[cfg(feature = "upstream-local-git")]
            return Ok(AnyUpstream::LocalGit(
                gitacl_upstream_local_git::LocalGit::from_env()?,
            ));
            #[cfg(not(feature = "upstream-local-git"))]
            return Err(absent("upstream-local-git"));
        }
        Some(_) => {
            bail!("invalid configuration: UPSTREAM_BACKEND must be github or local-git")
        }
    }
}

async fn identity_from_env(cfg: &mut GatewayConfig) -> Result<AnyIdentity> {
    match var("IDENTITY_PROVIDER").as_deref() {
        None | Some("oidc") => {
            #[cfg(feature = "identity-oidc")]
            {
                let oidc = gitacl_identity_oidc::Oidc::from_env()?;
                oidc.preload().await?;
                Ok(AnyIdentity::Oidc(Box::new(oidc)))
            }
            #[cfg(not(feature = "identity-oidc"))]
            {
                let _ = cfg;
                Err(absent("identity-oidc"))
            }
        }
        Some("dev") => {
            #[cfg(feature = "identity-dev")]
            {
                use gitacl_identity_dev::Dev;
                Dev::check_env(var)?;
                // SEC-19: without identity verification, only loopback listening is allowed.
                Dev::check_listen(
                    cfg.listen,
                    std::env::var("GITACL_DEV_ALLOW_REMOTE").as_deref() == Ok("1"),
                )?;
                // Dev test harnesses: no push rate limit unless explicitly requested.
                if std::env::var_os("GITACL_PUSHES_PER_MINUTE").is_none() {
                    cfg.limits.pushes_per_minute = usize::MAX;
                }
                tracing::warn!(
                    "IDENTITY_PROVIDER=dev: identity is the HTTP Basic username, unverified. Never use in production."
                );
                Ok(AnyIdentity::Dev(Dev::new()))
            }
            #[cfg(not(feature = "identity-dev"))]
            {
                let _ = cfg;
                Err(absent("identity-dev"))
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

    // Check order: served repository first (error message asserted by image tests).
    let mut cfg = GatewayConfig::from_env()?;
    let upstream = upstream_from_env()?;
    let tenants = SingleTenantResolver::from_env(upstream)?;
    let identity = identity_from_env(&mut cfg).await?;

    let tenant = tenants.tenant().clone();
    let real_upstream_base = upstream_base(var)?;
    let remote = upstream_repo_url(var, &tenant)?;
    let managed_reference = var("GITACL_JOSH_URL").is_none();
    let reference_git = if managed_reference {
        Some(
            ReferenceGitService::bind_with_upstream(
                cfg.reference.git_port,
                Some(real_upstream_base.clone()),
            )
            .await?,
        )
    } else {
        None
    };

    let http = http_client(&cfg)?;
    let maintenance = PackMaintenance::new(MaintenanceConfig::from_env()?);
    let josh = if var("GITACL_JOSH_URL").is_some() {
        tracing::info!("using externally managed josh-proxy (GITACL_JOSH_URL is set)");
        AnyJosh::Static(StaticJosh::from_env(maintenance)?)
    } else {
        #[cfg(feature = "josh-pool")]
        {
            let mut pool_cfg = PoolConfig::from_env()?;
            if let Some(service) = &reference_git {
                pool_cfg.remote = service.base_url();
                pool_cfg.require_auth = true;
            } else {
                pool_cfg.require_auth = tenants.upstream().has_token();
            }
            let pool = JoshPool::from_config(pool_cfg, maintenance)?;
            tracing::info!(
                max_workers = pool.config().max_workers,
                require_auth = pool.config().require_auth,
                "using managed josh-proxy pool"
            );
            AnyJosh::Pool(pool)
        }
        #[cfg(not(feature = "josh-pool"))]
        {
            return Err(absent("josh-pool"));
        }
    };
    // Build the fixed repository from configuration before probing the upstream. A temporary
    // control-plane outage must leave the process running and unready, so hardening probes can
    // recover it later instead of aborting startup.
    let root = reference_root(var, &cfg.state_dir);
    let reference = Arc::new(ReferenceRepository::with_config(
        root,
        tenant.clone(),
        cfg.reference,
    )?);
    if let Some(service) = &reference_git {
        service.register(reference.clone());
    }
    // Synchronize the private reference before serving traffic when the probe succeeds. GitHub
    // remains authoritative on every startup, including when a warm Railway volume is present.
    // The token is handed to Git through its hardened environment and is never written to the
    // reference volume.
    let resolution = match tenants.probe().await {
        Ok(Some(resolution)) => {
            if reference
                .synchronize(
                    &remote,
                    resolution.upstream.authorization.as_deref(),
                    "start",
                )
                .await
                .is_err()
            {
                tracing::warn!("initial reference synchronization unavailable");
            }
            Some(resolution)
        }
        Ok(None) => {
            tracing::warn!("fixed repository probe returned no repository; starting unready");
            None
        }
        Err(_error) => {
            tracing::warn!(
                error_kind = "upstream_probe_unavailable",
                "initial upstream probe unavailable; starting unready"
            );
            None
        }
    };
    let authorization = resolution
        .as_ref()
        .and_then(|r| r.upstream.authorization.clone());
    let mut policy = AclStore::with_source(JoshPolicy::with_reference(
        cfg.state_dir.clone(),
        http.clone(),
        reference,
        remote,
        authorization,
    ));
    // R1 bounds a concurrent permission load independently from the upstream head check.
    policy.limits.loading_wait = cfg.reference.rules_fail;
    // Load the synchronized permission state before the listener is announced. A failure is
    // retained as an unready state by the first probe and never falls back to an old head.
    if let Some(resolution) = resolution.as_ref() {
        if let Ok(lease) = josh.lease(&tenant, JoshOp::Read).await {
            let session = RepoSession {
                tenant: tenant.clone(),
                upstream: resolution.upstream.clone(),
                josh: lease,
            };
            if let Ok(head) = policy.head(&session).await {
                if policy.rules_at(&session, &head).await.is_err() {
                    tracing::warn!(
                        error_kind = "rules_unavailable",
                        "initial permission rules unavailable"
                    );
                }
            }
        }
    }
    tracing::info!(
        josh = josh.name(),
        upstream = tenants.upstream().kind(),
        "modules wired"
    );
    serve(Gateway {
        cfg,
        tenants,
        identity,
        policy,
        josh,
        http,
        telemetry: Telemetry::from_env(),
        reference_git,
    })
    .await
}
