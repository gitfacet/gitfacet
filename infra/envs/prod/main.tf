# SaaS, production. Le projet gitfacet-saas est créé par la racine staging : on lit son
# identifiant dans l'état de staging (même base, adresse dans PG_CONN_STR).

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

module "railway" {
  source             = "../../modules/railway"
  providers          = { railway = railway, railwayc = railwayc }
  environment_id     = railway_environment.production.id
  gateway_image      = var.gateway_image
  web_image          = var.web_image
  ghcr_pull_username = var.ghcr_pull_username
  ghcr_pull_token    = var.ghcr_pull_token
  web_domain         = var.web_domain
  gateway_domain     = var.gateway_domain
  secrets_version    = var.secrets_version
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
  }
  web_secret_variables = {
    CLERK_SECRET_KEY          = var.clerk_secret_key
    GITHUB_APP_ID             = var.github_app.id
    GITHUB_APP_PRIVATE_KEY    = var.github_app.private_key
    GITHUB_APP_WEBHOOK_SECRET = var.github_app.webhook_secret
    GITHUB_APP_CLIENT_ID      = var.github_app.client_id
    GITHUB_APP_CLIENT_SECRET  = var.github_app.client_secret
  }
}

# Décision D1 tranchée : l'application web/ est sur app.gitfacet.com (CNAME possible), la landing
# site/ sur www.gitfacet.com (racine infra/envs/site). La validation « pas de CNAME sur @ » du
# module dns reste un garde-fou : ne pas la contourner.
module "dns" {
  source    = "../../modules/dns"
  providers = { restapi.godaddy = restapi.godaddy }
  zone      = var.zone
  records   = merge(module.railway.dns_records, var.clerk_dns_records)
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

# Environnement sans validation, lu par le plan de prod sur demande de fusion (infra-ci.yml) :
# il ne contient que les clés Clerk de production.
resource "github_repository_environment" "plan" {
  count               = var.manage_github ? 1 : 0
  repository          = var.github_repository
  environment         = "production-plan"
  prevent_self_review = false
  can_admins_bypass   = false
}
