# SaaS staging. Creates the gitfacet-saas project (default environment "staging");
# production uses its own dedicated Railway project.

resource "railway_project" "saas" {
  name                     = "gitfacet-saas"
  workspace_id             = var.workspace_id
  default_environment_name = "staging"
  lifecycle {
    prevent_destroy = true
  }
}

module "clerk" {
  source                   = "../../modules/clerk"
  env_name                 = "staging"
  gateway_public_url       = "https://${var.gateway_domain}"
  manage_instance_settings = true
  jwt_template_name        = "git-acl-staging"
  # Test tenants (organizations and passwordless users) only when the two-tenant E2E needs them:
  # cd-saas.yml and infra-ci.yml set e2e_tenants_enabled from the repository variables
  # STAGING_E2E_ENABLED or STAGING_E2E_TENANTS_ENABLED. Off by default, so the first apply on the
  # Clerk production instance creates no test account.
  e2e_tenants = { for k, t in var.e2e_tenants : k => t if var.e2e_tenants_enabled }
}

# Clerk DNS records, in their own module instance: they depend on nothing from Railway, so
# cd-saas.yml creates them first (tofu apply -target=module.dns_clerk), waits until the issuer
# answers, and only then deploys the gateway, whose /ready health check needs the issuer.
module "dns_clerk" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = var.clerk_dns_records
}

module "railway" {
  source                         = "../../modules/railway"
  providers                      = { railway = railway, railwayc = railwayc }
  depends_on                     = [module.dns_clerk]
  environment_id                 = railway_project.saas.default_environment_id
  gateway_image                  = var.gateway_image
  web_image                      = var.web_image
  ghcr_pull_username             = var.ghcr_pull_username
  ghcr_pull_token                = var.ghcr_pull_token
  web_domain                     = var.web_domain
  gateway_domain                 = var.gateway_domain
  secrets_version                = var.secrets_version
  web_cdn_enabled                = var.web_cdn_enabled
  otel_exporter_otlp_endpoint    = var.otel_exporter_otlp_endpoint
  otel_exporter_otlp_headers     = var.otel_exporter_otlp_headers
  otel_traces_sampler_arg        = var.otel_traces_sampler_arg
  otel_exporter_otlp_compression = var.otel_exporter_otlp_compression
  # Railway soft-deletes volumes for 48 hours and keeps deleted volume names in project.volumes,
  # so an environment-scoped name avoids colliding with the deleted "josh-cache" tombstone left
  # when the former production environment was removed from gitfacet-saas.
  josh_cache_volume_name = "josh-cache-staging"
  gateway_variables = {
    IDENTITY_PROVIDER  = "oidc"
    OIDC_ISSUER        = var.oidc_issuer
    OIDC_CLI_CLIENT_ID = module.clerk.gfct_client_id
    OIDC_AUDIENCES     = "https://${var.gateway_domain}"
    PUBLIC_URL         = "https://${var.gateway_domain}"
  }
  web_variables = {
    NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY = var.clerk_publishable_key
    NEXT_PUBLIC_CLERK_SIGN_IN_URL     = "/sign-in"
    NEXT_PUBLIC_CLERK_SIGN_UP_URL     = "/sign-up"
    GITACL_PUBLIC_URL                 = "https://${var.gateway_domain}"
    APP_URL                           = "https://${var.web_domain}"
    GITHUB_APP_SLUG                   = var.github_app.slug
  }
  web_secret_variables = {
    CLERK_SECRET_KEY         = var.clerk_secret_key
    GITHUB_APP_ID            = var.github_app.id
    GITHUB_APP_PRIVATE_KEY   = var.github_app.private_key
    GITHUB_WEBHOOK_SECRET    = var.github_app.webhook_secret
    GITHUB_APP_CLIENT_ID     = var.github_app.client_id
    GITHUB_APP_CLIENT_SECRET = var.github_app.client_secret
  }
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = module.railway.dns_records
}

# Migration from GoDaddy (Mastercard/restapi) to Cloudflare: records created through the GoDaddy
# v3 API are dropped from the state without any call to GoDaddy (no token needed); the
# cloudflare_dns_record resources above recreate them in the Cloudflare zone. No-op when the
# state holds none.
removed {
  from = module.dns.restapi_object.record
  lifecycle {
    destroy = false
  }
}

module "github" {
  count       = var.manage_github ? 1 : 0
  source      = "../../modules/github"
  repository  = var.github_repository
  environment = "staging"
  environment_variables = {
    WEB_URL        = "https://${var.web_domain}"
    GATEWAY_URL    = "https://${var.gateway_domain}"
    OIDC_ISSUER    = var.oidc_issuer
    GFCT_CLIENT_ID = module.clerk.gfct_client_id
  }
}

# Unprotected environment read by the staging plan on pull requests (infra-ci.yml): holds only the
# staging Clerk keys, OIDC_ISSUER and CLERK_DNS_RECORDS (infra/bootstrap/clerk-instance.sh apply).
# Today neither this resource nor module.github is applied: INFRA_GITHUB_TOKEN is empty, so
# tofu-env.sh sets manage_github=false. "staging-plan" was created by clerk-instance.sh apply, and
# the "staging" environment has no branch rule yet. module.github would limit "staging" to the main
# branch once INFRA_GITHUB_TOKEN holds a token allowed to administer the repository.
resource "github_repository_environment" "plan" {
  count               = var.manage_github ? 1 : 0
  repository          = var.github_repository
  environment         = "staging-plan"
  prevent_self_review = false
  can_admins_bypass   = false
}
