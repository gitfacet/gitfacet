# Open-source demo: project gitfacet-oss-demo, gateway service running the private image
# ghcr.io/gitfacet/gitfacet-gateway-oss built from dist/release by cd-railway.yml, demo OAuth client,
# demo.gitfacet.com domain and DNS, main branch ruleset.

resource "railway_project" "this" {
  name                     = "gitfacet-oss-demo"
  workspace_id             = var.workspace_id
  default_environment_name = "production"
  lifecycle {
    prevent_destroy = true
  }
}

module "clerk" {
  source             = "../../modules/clerk"
  env_name           = "oss-demo"
  gateway_public_url = "https://${var.demo_domain}"
}

locals {
  # ORG_DOMAIN and OIDC_ORG_ID are optional IdP defense-in-depth filters per ADR-013.
  # .org/users.yaml remains the strict repository membership allowlist.
  org_variables = merge(
    var.oidc_org_id == "" ? {} : { OIDC_ORG_ID = var.oidc_org_id },
    var.org_domain == "" ? {} : { ORG_DOMAIN = var.org_domain },
  )
}

resource "railway_service" "gateway" {
  environment_id = railway_project.this.default_environment_id
  name           = "gateway"
  source         = { image = { image = var.gateway_image } }
  deploy = {
    registry_credentials = { username = var.ghcr_pull_username, password = var.ghcr_pull_token }
    healthcheck_path     = "/ready"
    healthcheck_timeout  = 60
    # ON_FAILURE with Railway's default of 10 retries: Railway stores the default as no value,
    # so setting restart_policy_max_retries = 10 showed a change in every plan.
    restart_policy_type = "ON_FAILURE"
  }
  # Railway keeps the builder the service had when it was built from the Dockerfile and ignores it
  # for an image source: without it every plan proposes DOCKERFILE -> null.
  build = { builder = "DOCKERFILE" }
  variables = merge({
    IDENTITY_PROVIDER      = "oidc"
    OIDC_ISSUER            = var.oidc_issuer
    OIDC_CLI_CLIENT_ID     = module.clerk.gfct_client_id
    OIDC_MAX_LIFETIME_SECS = var.oidc_max_lifetime_secs
    PUBLIC_URL             = "https://${var.demo_domain}"
    GITHUB_REPO            = var.demo_github_repo
    PORT                   = "8080"
  }, local.org_variables)
  # GITHUB_TOKEN: managed here once the DEMO_GITHUB_TOKEN secret exists; until then the value set
  # by hand in Railway is kept as is.
  # nonsensitive: only whether the token is set shows in the plan, never its value.
  secret_variables = nonsensitive(var.demo_github_token == "") ? {} : { GITHUB_TOKEN = var.demo_github_token }
  # A new token changes the version, so Railway receives it again; only a hash is stored.
  secret_variables_version = nonsensitive(var.demo_github_token == "") ? null : nonsensitive(sha256(var.demo_github_token))
  preserve_variables       = nonsensitive(var.demo_github_token == "") ? ["GITHUB_TOKEN"] : []
  wait_for_deployment      = { timeout = "15m" }
}

resource "railway_custom_domain" "gateway" {
  provider       = railwayc
  domain         = var.demo_domain
  environment_id = railway_project.this.default_environment_id
  service_id     = railway_service.gateway.railway_id
  target_port    = 8080
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = merge({
    gateway-route = {
      name = railway_custom_domain.gateway.host_label == "" ? "@" : railway_custom_domain.gateway.host_label
      type = "CNAME"
      data = railway_custom_domain.gateway.dns_record_value
    }
    gateway-verify = {
      name = railway_custom_domain.gateway.verification_host_label
      type = "TXT"
      data = railway_custom_domain.gateway.verification_record_value
    }
  }, var.clerk_dns_records)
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
  manage_main_ruleset = true
}
