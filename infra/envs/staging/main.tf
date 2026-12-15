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

# Sign-in runs in the web app (Better Auth, web/lib/server/auth.ts), which is also the OIDC
# issuer the gateway trusts. gfct is a public client seeded by web/db/migrations/0005_better_auth.sql.
locals {
  oidc_issuer    = "https://${var.web_domain}/api/auth"
  gfct_client_id = "gfct"

  # Transactional email: Resend's SMTP relay when RESEND_API_KEY is set (web/lib/server/mailer.ts),
  # sending from the web domain; Better Auth Infrastructure otherwise. EMAIL_FROM is only set with
  # SMTP on, and empty optional secrets are left out rather than sent to Railway as "".
  smtp_enabled = nonsensitive(var.resend_api_key != "")

  web_email_variables = {
    for k, v in { EMAIL_FROM = coalesce(var.email_from, "GitFacet <no-reply@${var.web_domain}>") } : k => v if local.smtp_enabled
  }

  web_optional_secrets = {
    for k, v in { BETTER_AUTH_API_KEY = var.better_auth_api_key, SMTP_PASSWORD = var.resend_api_key } : k => v if v != ""
  }
}

module "resend" {
  source          = "../../modules/resend"
  domain          = var.web_domain
  zone            = var.zone
  dkim_public_key = var.resend_dkim_public_key
  region          = var.resend_region
}

module "railway" {
  source                         = "../../modules/railway"
  providers                      = { railway = railway, railwayc = railwayc }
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
    OIDC_ISSUER        = local.oidc_issuer
    OIDC_CLI_CLIENT_ID = local.gfct_client_id
    # ID tokens are issued to gfct (aud = gfct); machine tokens are matched by sub, not aud.
    OIDC_AUDIENCES = local.gfct_client_id
    PUBLIC_URL     = "https://${var.gateway_domain}"
    # Where gfct exchanges a service account's client ID and secret, advertised by discovery.
    GITFACET_TOKEN_ENDPOINT = "https://${var.web_domain}/api/oauth/token"
  }
  web_variables = merge({
    GITACL_PUBLIC_URL = "https://${var.gateway_domain}"
    APP_URL           = "https://${var.web_domain}"
    BETTER_AUTH_URL   = "https://${var.web_domain}"
    GITHUB_APP_SLUG   = var.github_app.slug
    GOOGLE_CLIENT_ID  = var.google_client_id
  }, local.web_email_variables)
  web_secret_variables = merge({
    BETTER_AUTH_SECRET       = var.better_auth_secret
    GOOGLE_CLIENT_SECRET     = var.google_client_secret
    GITHUB_APP_ID            = var.github_app.id
    GITHUB_APP_PRIVATE_KEY   = var.github_app.private_key
    GITHUB_WEBHOOK_SECRET    = var.github_app.webhook_secret
    GITHUB_APP_CLIENT_ID     = var.github_app.client_id
    GITHUB_APP_CLIENT_SECRET = var.github_app.client_secret
  }, local.web_optional_secrets)
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = merge(module.railway.dns_records, module.resend.dns_records)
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
    OIDC_ISSUER    = local.oidc_issuer
    GFCT_CLIENT_ID = local.gfct_client_id
  }
}

# Unprotected environment read by the staging plan on pull requests (infra-ci.yml): holds only the
# staging Better Auth secrets and Google client (see infra/README.md).
# Today neither this resource nor module.github is applied: INFRA_GITHUB_TOKEN is empty, so
# tofu-env.sh sets manage_github=false. "staging-plan" was created by hand, and
# the "staging" environment has no branch rule yet. module.github would limit "staging" to the main
# branch once INFRA_GITHUB_TOKEN holds a token allowed to administer the repository.
resource "github_repository_environment" "plan" {
  count               = var.manage_github ? 1 : 0
  repository          = var.github_repository
  environment         = "staging-plan"
  prevent_self_review = false
  can_admins_bypass   = false
}
