# SaaS project: web app, gateway, managed Postgres, and gateway_cache, in ONE Railway environment.
# lachieh/railway scopes every setting per environment; custom domains go through
# terraform-community-providers/railway (railwayc), which is the only provider that returns the
# expected DNS records.

resource "random_password" "internal_api_secret" {
  length  = 64
  special = false
}

resource "random_password" "github_state_secret" {
  length  = 64
  special = false
}

resource "railway_database" "postgres" {
  environment_id = var.environment_id
  name           = "postgres"
  engine         = "postgres"
}

resource "railway_volume" "gateway_cache" {
  environment_id = var.environment_id
  name           = var.gateway_cache_volume_name
  size_mb        = var.gateway_cache_size_mb
  # Railway adds these alerts to every volume and keeps them: without them the plan proposes to
  # remove 80 and 95 on every run.
  usage_alerts = [80, 95, 100]
}

# Transitional two-step cutover: keep the legacy josh_cache volume unmounted while
# railway_service.gateway switches /cache to gateway_cache; removed in the follow-up PR.
resource "railway_volume" "josh_cache" {
  environment_id = var.environment_id
  name           = var.legacy_josh_cache_volume_name
  size_mb        = var.gateway_cache_size_mb
  usage_alerts   = [80, 95, 100]
  lifecycle {
    enabled = var.legacy_josh_cache_volume_name != ""
  }
}

# Every variable each service receives. infra/tests/service-env.py checks these names against the
# code of the images (server/, web/): a variable an image requires that its service lacks, or a
# variable nothing reads, fails the dry run. Names only reach that check (output variable_names).
locals {
  web_variables = merge(var.web_variables, { PORT = "3000", HOSTNAME = "::" })
  web_secret_variables = merge(var.web_secret_variables, {
    INTERNAL_API_SECRET = random_password.internal_api_secret.result
    GITHUB_STATE_SECRET = random_password.github_state_secret.result
  })
  web_variable_references = {
    DATABASE_URL = { resource = railway_database.postgres.address, output = "DATABASE_URL" }
  }
  gateway_variables = merge(var.gateway_variables, {
    PORT = "8080"
    # web over Railway's private network: plain http (the gateway accepts it for a
    # .railway.internal host) on web's own port. web listens on :: (HOSTNAME above), so it
    # answers over both IPv6 and IPv4.
    GITFACET_CONTROL_URL = "http://web.railway.internal:3000"
    GITACL_CACHE_DIR     = "/cache"
    GITACL_UPSTREAM_URL  = "https://github.com"
    # Read by Railway, not by the image: start as root so dist/saas/entrypoint.sh can hand the
    # volume (mounted as root) to user git before dropping privileges.
    RAILWAY_RUN_UID                = "0"
    OTEL_TRACES_SAMPLER_ARG        = var.otel_traces_sampler_arg
    OTEL_EXPORTER_OTLP_COMPRESSION = var.otel_exporter_otlp_compression
    }, var.otel_exporter_otlp_endpoint == "" ? {} : {
    OTEL_EXPORTER_OTLP_ENDPOINT = var.otel_exporter_otlp_endpoint
  })
  gateway_secret_variables = merge(var.gateway_secret_variables, var.otel_exporter_otlp_headers == "" ? {} : {
    OTEL_EXPORTER_OTLP_HEADERS = var.otel_exporter_otlp_headers
    }, {
    INTERNAL_API_SECRET = random_password.internal_api_secret.result
  })
}

resource "railway_service" "web" {
  environment_id = var.environment_id
  name           = "web"
  source         = { image = { image = var.web_image } }
  deploy = {
    registry_credentials = { username = var.ghcr_pull_username, password = var.ghcr_pull_token }
    healthcheck_path     = "/api/health"
    healthcheck_timeout  = 120
    # ON_FAILURE with Railway's default of 10 retries: Railway stores the default as no value,
    # so setting restart_policy_max_retries = 10 showed a change in every plan.
    restart_policy_type = "ON_FAILURE"
    # Migrations run inside the private network before traffic cutover: a failure keeps the
    # previous version serving traffic.
    pre_deploy_command = var.web_migrate_command
  }
  variables                = local.web_variables
  secret_variables         = local.web_secret_variables
  secret_variables_version = var.secrets_version
  variable_references      = local.web_variable_references
  # Railway CDN (edge cache), web only. Every path of web/ answers `private, no-store` (the
  # catch-all rule of web/next.config.ts, `no-store` on /api; web/lib/cache-policy.test.ts checks
  # every page and route), which Railway never caches, except an explicit public list: build
  # assets (/_next/static, immutable), the files of public/ and /llms.txt. HTML is
  # never cached even if a page later sends a public max-age, and a deploy (rollbacks included)
  # purges everything. Disabled = `enabled = false`, not a missing block: the provider leaves the
  # setting untouched on Railway when the block is absent. See infra/README.md.
  cdn = var.web_cdn_enabled ? {
    enabled         = true
    html_caching    = "never"
    purge_on_deploy = "all"
  } : { enabled = false, html_caching = null, purge_on_deploy = null }
  wait_for_deployment = { timeout = "15m" }
}

resource "railway_service" "gateway" {
  environment_id = var.environment_id
  name           = "gateway"
  source         = { image = { image = var.gateway_image } }
  deploy = {
    registry_credentials = { username = var.ghcr_pull_username, password = var.ghcr_pull_token }
    healthcheck_path     = "/ready"
    healthcheck_timeout  = 120
    # ON_FAILURE with Railway's default of 10 retries: Railway stores the default as no value,
    # so setting restart_policy_max_retries = 10 showed a change in every plan.
    restart_policy_type = "ON_FAILURE"
    # null (the default) leaves Railway's plan limits as they are.
    limit_override = var.gateway_memory_bytes == null ? null : { memory_bytes = var.gateway_memory_bytes }
  }
  variables                = local.gateway_variables
  secret_variables         = local.gateway_secret_variables
  secret_variables_version = var.secrets_version
  volume_mounts            = { "/cache" = railway_volume.gateway_cache.name }
  # Never cached at the edge: git traffic and discovery stay uncached even if someone turns the
  # CDN on in the dashboard (an absent block would not undo that).
  cdn                 = { enabled = false }
  wait_for_deployment = { timeout = "15m" }
  depends_on          = [railway_service.web]
}

# domain_mode "custom": our own domains, whose DNS records the dns module publishes. "railway":
# fixed *.up.railway.app addresses, no DNS and no Cloudflare. `lifecycle.enabled` (not count)
# keeps the addresses of the custom domains unchanged, so existing roots plan no change.
resource "railway_custom_domain" "web" {
  provider       = railwayc
  domain         = var.web_domain
  environment_id = var.environment_id
  service_id     = railway_service.web.railway_id
  target_port    = 3000
  lifecycle {
    enabled = var.domain_mode == "custom"
  }
}

resource "railway_custom_domain" "gateway" {
  provider       = railwayc
  domain         = var.gateway_domain
  environment_id = var.environment_id
  service_id     = railway_service.gateway.railway_id
  target_port    = 8080
  lifecycle {
    enabled = var.domain_mode == "custom"
  }
}

resource "railway_service_domain" "web" {
  provider       = railwayc
  subdomain      = var.web_domain
  environment_id = var.environment_id
  service_id     = railway_service.web.railway_id
  target_port    = 3000
  lifecycle {
    enabled = var.domain_mode == "railway"
  }
}

resource "railway_service_domain" "gateway" {
  provider       = railwayc
  subdomain      = var.gateway_domain
  environment_id = var.environment_id
  service_id     = railway_service.gateway.railway_id
  target_port    = 8080
  lifecycle {
    enabled = var.domain_mode == "railway"
  }
}
