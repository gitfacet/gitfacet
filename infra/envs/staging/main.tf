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

  # Transactional email: Resend's SMTP relay when RESEND_API_KEY is set (web/lib/server/mailer.ts);
  # Better Auth Infrastructure otherwise. Staging has its own Resend key but sends from the
  # production domain (gitfacet.com, one verified domain in Resend), so it publishes no DNS record:
  # envs/prod owns the Resend records. EMAIL_FROM is only set with SMTP on, and empty optional
  # secrets are left out rather than sent to Railway as "".
  smtp_enabled = nonsensitive(var.resend_api_key != "")

  web_email_variables = {
    for k, v in { EMAIL_FROM = coalesce(var.email_from, "GitFacet Staging <no-reply@${var.zone}>") } : k => v if local.smtp_enabled
  }

  # Invite-only beta: the admins of this workspace are the GitFacet admins (/admin).
  web_admin_variables = {
    for k, v in { GITFACET_ADMIN_ORG_ID = var.gitfacet_admin_org_id } : k => v if v != ""
  }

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
    } : k => v if v != ""
  }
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
  gateway_cache_volume_name = "git-acl-cache-staging"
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
  }, local.web_email_variables, local.web_admin_variables, local.web_storage_variables)
  web_secret_variables = merge({
    BETTER_AUTH_SECRET         = var.better_auth_secret
    GOOGLE_CLIENT_SECRET       = var.google_client_secret
    GITHUB_OAUTH_CLIENT_SECRET = var.github_oauth_client_secret
    GITHUB_APP_ID              = var.github_app.id
    GITHUB_APP_PRIVATE_KEY     = var.github_app.private_key
    GITHUB_WEBHOOK_SECRET      = var.github_app.webhook_secret
    GITHUB_APP_CLIENT_ID       = var.github_app.client_id
    GITHUB_APP_CLIENT_SECRET   = var.github_app.client_secret
  }, local.web_optional_secrets)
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

# Gateway cache volume replaced by gateway_cache (git-acl-cache-staging, ADR-021): the former
# josh_cache volume (josh-cache-staging) is dropped from the state without any call to Railway, so
# the gateway switches its /cache mount to the new volume in place. Destroying it instead fails:
# OpenTofu orders the destroy before the gateway update, and the provider refuses to delete a
# volume the gateway still mounts. The old volume stays in Railway until it is deleted on purpose.
# No-op when the state holds none.
removed {
  from = module.railway.railway_volume.josh_cache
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
