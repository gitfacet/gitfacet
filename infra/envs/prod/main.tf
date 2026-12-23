# SaaS production. Production has its own Railway project and state, isolated from staging.

resource "railway_project" "saas_prod" {
  name                     = "gitfacet-saas-prod"
  workspace_id             = var.workspace_id
  default_environment_name = "production"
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
  # sending from the web domain (gitfacet.com, whose DNS records this root owns); Better Auth
  # Infrastructure otherwise. EMAIL_FROM is only set with SMTP on, and empty optional secrets are
  # left out rather than sent to Railway as "".
  smtp_enabled = nonsensitive(var.resend_api_key != "")

  web_email_variables = {
    for k, v in { EMAIL_FROM = coalesce(var.email_from, "GitFacet <no-reply@${var.web_domain}>") } : k => v if local.smtp_enabled
  }

  # Invite-only beta: the admins of this workspace are the GitFacet admins (/admin).
  web_admin_variables = {
    for k, v in { GITFACET_ADMIN_ORG_ID = var.gitfacet_admin_org_id } : k => v if v != ""
  }

  # Only the activation flag and public slug may leave the sensitive App object.
  github_ci_enabled = nonsensitive(var.github_ci_app == null ? false : alltrue([
    for value in var.github_ci_app : value != null && value != ""
  ]))
  web_ci_variables = local.github_ci_enabled ? {
    for k, v in {
      GITHUB_CI_MODE          = "github"
      GITHUB_CI_APP_SLUG      = nonsensitive(var.github_ci_app.slug)
      GITHUB_CI_OIDC_AUDIENCE = var.github_ci_oidc_audience
    } : k => v if v != ""
  } : {}
  web_ci_secrets = local.github_ci_enabled ? {
    GITHUB_CI_APP_ID            = var.github_ci_app.id
    GITHUB_CI_APP_PRIVATE_KEY   = var.github_ci_app.private_key
    GITHUB_CI_APP_CLIENT_ID     = var.github_ci_app.client_id
    GITHUB_CI_APP_CLIENT_SECRET = var.github_ci_app.client_secret
  } : {}

  # Managed CI on Fly Machines. Its jobs carry an identity token, so it needs the signing key too.
  fly_ci_enabled = nonsensitive(alltrue([
    for value in [var.fly_api_token, var.fly_ci_org, var.fly_ci_runner_image, var.ci_job_oidc_private_key] : value != ""
  ]))
  web_fly_ci_variables = local.fly_ci_enabled ? {
    for k, v in {
      FLY_CI_MODE          = "fly"
      FLY_CI_ORG           = var.fly_ci_org
      FLY_CI_RUNNER_IMAGE  = var.fly_ci_runner_image
      FLY_CI_REGION        = var.fly_ci_region
      FLY_CI_OIDC_AUDIENCE = var.fly_ci_oidc_audience
    } : k => v if v != ""
  } : {}
  web_fly_ci_secrets = local.fly_ci_enabled ? { FLY_API_TOKEN = var.fly_api_token } : {}

  web_storage_variables = {
    for k, v in {
      GITHUB_STORAGE_MODE                     = var.github_storage_mode
      GITHUB_STORAGE_ORG                      = var.github_storage_org
      GITHUB_STORAGE_INSTALLATION_ID          = var.github_storage_installation_id
      GITHUB_STORAGE_POOL                     = var.github_storage_pool
      GITHUB_STORAGE_MUTATION_CONCURRENCY     = var.github_storage_mutation_concurrency
      GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS = var.github_storage_mutation_min_interval_ms
      GITHUB_STORAGE_MAX_RETRIES              = var.github_storage_max_retries
    } : k => v if v != ""
  }

  web_optional_secrets = {
    for k, v in {
      BETTER_AUTH_API_KEY            = var.better_auth_api_key
      SMTP_PASSWORD                  = var.resend_api_key
      SLACK_BOT_TOKEN                = var.slack_bot_token
      GITHUB_STORAGE_APP_ID          = var.github_storage_app_id
      GITHUB_STORAGE_APP_PRIVATE_KEY = var.github_storage_app_private_key
      CI_JOB_OIDC_PRIVATE_KEY        = var.ci_job_oidc_private_key
    } : k => v if v != ""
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
  environment_id                 = railway_project.saas_prod.default_environment_id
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
    GITACL_PUBLIC_URL      = "https://${var.gateway_domain}"
    APP_URL                = "https://${var.web_domain}"
    BETTER_AUTH_URL        = "https://${var.web_domain}"
    GITHUB_APP_SLUG        = var.github_app.slug
    GOOGLE_CLIENT_ID       = var.google_client_id
    GITHUB_OAUTH_CLIENT_ID = var.github_oauth_client_id
  }, local.web_email_variables, local.web_admin_variables, local.web_storage_variables, local.web_ci_variables, local.web_fly_ci_variables)
  web_secret_variables = merge({
    BETTER_AUTH_SECRET         = var.better_auth_secret
    GOOGLE_CLIENT_SECRET       = var.google_client_secret
    GITHUB_OAUTH_CLIENT_SECRET = var.github_oauth_client_secret
    GITHUB_APP_ID              = var.github_app.id
    GITHUB_APP_PRIVATE_KEY     = var.github_app.private_key
    GITHUB_WEBHOOK_SECRET      = var.github_app.webhook_secret
    GITHUB_APP_CLIENT_ID       = var.github_app.client_id
    GITHUB_APP_CLIENT_SECRET   = var.github_app.client_secret
  }, local.web_optional_secrets, local.web_ci_secrets, local.web_fly_ci_secrets)
}

# Public names: git.gitfacet.com serves the Railway gateway with DNS-only records, and the
# records stay DNS only. The apex gitfacet.com (the web service custom domain)
# is published by envs/apex-bridge, which owns the apex record, its _railway-verify TXT record,
# www and the zone edge settings, and reads the web domain values from the web_domain output
# below. Production therefore declares no apex record and no zone setting.
module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  # The Resend DKIM and DMARC records sit on resend._domainkey and _dmarc, names apex-bridge does not own.
  records = merge(
    { for k, r in module.railway.dns_records : k => r if startswith(k, "gateway-") },
    module.resend.dns_records,
  )
}

# Resend Return-Path CNAMEs (send, rsend), also names apex-bridge does not own. A CNAME must be
# alone on its name and Cloudflare refuses to create one while another record exists there, so
# these wait for module.dns: in the same apply, the MX and TXT records that sat on `send` before
# (keys resend-mx and resend-spf of module.dns) are deleted first, then the CNAMEs are created.
module "dns_resend" {
  source     = "../../modules/dns"
  zone_id    = var.cloudflare_zone_id
  zone       = var.zone
  records    = module.resend.return_path_records
  depends_on = [module.dns]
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
  count               = var.manage_github ? 1 : 0
  source              = "../../modules/github"
  repository          = var.github_repository
  environment         = "production"
  reviewer_user_ids   = var.reviewer_user_ids
  manage_main_ruleset = false
  environment_variables = {
    WEB_URL        = "https://${var.web_domain}"
    GATEWAY_URL    = "https://${var.gateway_domain}"
    OIDC_ISSUER    = local.oidc_issuer
    GFCT_CLIENT_ID = local.gfct_client_id
  }
}
