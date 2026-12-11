# SaaS production. The gitfacet-saas project is created by the staging root: we read its
# project ID from staging state (same database, connection string in PG_CONN_STR).

data "terraform_remote_state" "staging" {
  backend = "pg"
  config = {
    schema_name = "staging"
  }
}

resource "railway_environment" "production" {
  project_id = data.terraform_remote_state.staging.outputs.project_id
  name       = "production"
  lifecycle {
    prevent_destroy = true
  }
}

module "clerk" {
  source                   = "../../modules/clerk"
  env_name                 = "production"
  gateway_public_url       = "https://${var.gateway_domain}"
  manage_instance_settings = true
  jwt_template_name        = "git-acl"
  e2e_tenants              = {}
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
  source             = "../../modules/railway"
  providers          = { railway = railway, railwayc = railwayc }
  depends_on         = [module.dns_clerk]
  environment_id     = railway_environment.production.id
  gateway_image      = var.gateway_image
  web_image          = var.web_image
  ghcr_pull_username = var.ghcr_pull_username
  ghcr_pull_token    = var.ghcr_pull_token
  web_domain         = var.web_domain
  gateway_domain     = var.gateway_domain
  secrets_version    = var.secrets_version
  web_cdn_enabled    = var.web_cdn_enabled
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
    CLERK_GIT_JWT_TEMPLATE            = "git-acl"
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

# Unified domain split: gitfacet.com serves the Railway web/ application through Cloudflare apex
# CNAME flattening, with DNS-only Railway records. www.gitfacet.com is a proxied placeholder that
# the site-edge module redirects to the canonical apex. git.gitfacet.com serves the Railway gateway
# with DNS-only records. Clerk records remain DNS-only as required by Clerk.
module "edge" {
  source         = "../../modules/site-edge"
  zone_id        = var.cloudflare_zone_id
  canonical_host = var.web_domain
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = merge(module.railway.dns_records, {
    "web-www" = { name = "www", type = "AAAA", data = "100::", ttl = 1, proxied = true }
  })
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
    OIDC_ISSUER    = var.oidc_issuer
    GFCT_CLIENT_ID = module.clerk.gfct_client_id
  }
}

# Unprotected environment read by the prod plan on pull requests (infra-ci.yml): holds only the
# production Clerk keys, OIDC_ISSUER and CLERK_DNS_RECORDS (infra/bootstrap/clerk-instance.sh apply).
resource "github_repository_environment" "plan" {
  count               = var.manage_github ? 1 : 0
  repository          = var.github_repository
  environment         = "production-plan"
  prevent_self_review = false
  can_admins_bypass   = false
}
