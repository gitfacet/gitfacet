# Load-test (stress) environment: project gitfacet-stress, in the "Git Facet" workspace like every
# other root, but a project of its own, so this root cannot reach the staging, production or demo
# services. Started only by .github/workflows/stress.yml (manual dispatch):
#
#   active = false  the empty project, the Clerk objects and the test accounts: no running cost.
#   active = true   plus the all-in-one open-source gateway (dist/ image) on a fixed
#                   *.up.railway.app address, sized like the instance stress-tested on Dec 11,
#                   2026, serving the synthetic repository var.fixture_repo.
#
# stress.yml applies active = true at the start of a run and active = false at the end, even when
# the load suite fails. No workflow ever runs `tofu destroy`.

locals {
  public_url = "https://${var.gateway_subdomain}.up.railway.app"
  # Identities of the synthetic repository (tests/e2e/load/gen-repo.py, large profile): the
  # super-admin, u01..u24 and `wide`. Each gets a Clerk test account; the load suite binds them
  # to .org/users.yaml by their Clerk user id (tests/e2e/load/remote.sh seed).
  identities = toset(concat(["admin", "wide"], [for i in range(1, var.identity_count + 1) : format("u%02d", i)]))
}

resource "railway_project" "this" {
  name                     = "gitfacet-stress"
  workspace_id             = var.workspace_id
  default_environment_name = "production"
  lifecycle {
    prevent_destroy = true
  }
}

# Clerk application gitfacet-stress (development instance, infra/bootstrap/clerk-instances.json),
# used by this root only: CLI OAuth client and the Git JWT template the load suite mints from.
module "clerk" {
  source             = "../../modules/clerk"
  env_name           = "stress"
  gateway_public_url = local.public_url
  jwt_template_name  = "git-acl-stress"
}

resource "clerk_user" "load" {
  for_each                  = local.identities
  email_addresses           = ["${each.key}@stress.gitfacet.test"]
  skip_password_requirement = true
}

resource "railway_service" "gateway" {
  environment_id = railway_project.this.default_environment_id
  name           = "gateway"
  source         = { image = { image = var.gateway_image } }
  deploy = {
    registry_credentials = { username = var.ghcr_pull_username, password = var.ghcr_pull_token }
    healthcheck_path     = "/ready"
    healthcheck_timeout  = 120
    restart_policy_type  = "ON_FAILURE"
    limit_override       = { memory_bytes = var.gateway_memory_bytes, cpu = var.gateway_vcpus }
  }
  variables = {
    IDENTITY_PROVIDER  = "oidc"
    OIDC_ISSUER        = var.oidc_issuer
    OIDC_AUDIENCES     = local.public_url
    OIDC_CLI_CLIENT_ID = module.clerk.gfct_client_id
    PUBLIC_URL         = local.public_url
    GITHUB_REPO        = var.fixture_repo
    PORT               = "8080"
    # Same as the local load suite (tests/e2e/load/lib.sh): the push rate limit is not what
    # is measured.
    GITACL_PUSHES_PER_MINUTE = "600"
  }
  # Token of the synthetic repository only (read and write, for pushes).
  secret_variables         = { GITHUB_TOKEN = var.fixture_token }
  secret_variables_version = nonsensitive(sha256(var.fixture_token))
  cdn                      = { enabled = false }
  wait_for_deployment      = { timeout = "15m" }
  lifecycle {
    enabled = var.active
  }
}

resource "railway_service_domain" "gateway" {
  provider       = railwayc
  subdomain      = var.gateway_subdomain
  environment_id = railway_project.this.default_environment_id
  service_id     = railway_service.gateway.railway_id
  target_port    = 8080
  lifecycle {
    enabled = var.active
  }
}
