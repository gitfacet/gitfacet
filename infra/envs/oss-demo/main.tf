# Open-source demo: project gitfacet-oss-demo, gateway service deployed by `railway up`
# (cd-railway.yml), demo OAuth client, demo.gitfacet.com domain and DNS, main branch ruleset.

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
  # SEC-02: gateway fails to start without ORG_DOMAIN or OIDC_ORG_ID.
  org_variables = merge(
    var.oidc_org_id == "" ? {} : { OIDC_ORG_ID = var.oidc_org_id },
    var.org_domain == "" ? {} : { ORG_DOMAIN = var.org_domain },
  )
}

resource "railway_service" "gateway" {
  environment_id = railway_project.this.default_environment_id
  name           = "gateway"
  source         = { empty = {} }
  # Same settings as dist/railway/railway.toml: without this copy, every apply would reset
  # defaults that railway.toml overrides on the next deployment.
  build = { builder = "DOCKERFILE", dockerfile_path = "Dockerfile" }
  deploy = {
    healthcheck_path           = "/ready"
    healthcheck_timeout        = 60
    restart_policy_type        = "ON_FAILURE"
    restart_policy_max_retries = 10
  }
  variables = merge({
    IDENTITY_PROVIDER      = "oidc"
    OIDC_ISSUER            = var.oidc_issuer
    OIDC_CLI_CLIENT_ID     = module.clerk.gfct_client_id
    OIDC_MAX_LIFETIME_SECS = var.oidc_max_lifetime_secs
    PUBLIC_URL             = "https://${var.demo_domain}"
    GITHUB_REPO            = var.demo_github_repo
    PORT                   = "8080"
  }, local.org_variables)
  # Set once manually in Railway, never managed here.
  preserve_variables = ["GITHUB_TOKEN"]
}

check "oidc_org_restriction" {
  assert {
    condition     = var.oidc_org_id != "" || var.org_domain != ""
    error_message = "Neither oidc_org_id nor org_domain is set: the gateway will refuse to start (SEC-02, fail-closed)."
  }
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
  records = {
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
  }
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
