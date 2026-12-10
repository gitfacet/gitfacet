terraform {
  required_providers {
    railway    = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc   = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
    random     = { source = "hashicorp/random", version = "~> 3.9" }
    clerk      = { source = "buildwithdeck/clerk", version = "~> 0.7.3" }
    cloudflare = { source = "cloudflare/cloudflare", version = "~> 5.0" }
    # Migration only: see the provider "restapi" stub below.
    restapi = { source = "Mastercard/restapi", version = "~> 3.0.0" }
    github  = { source = "integrations/github", version = "~> 6.13" }
  }
}

# Jeton d'espace de travail Railway (RAILWAY_API_TOKEN), accepté tel quel par les deux fournisseurs.
provider "railway" {
  token = var.railway_token
}

provider "railwayc" {
  token = var.railway_token
}

# Clé lue dans CLERK_API_KEY (posée par infra/scripts/tofu-env.sh).
provider "clerk" {}

# Jeton lu dans GITHUB_TOKEN (INFRA_GITHUB_TOKEN, posé par infra/scripts/tofu-env.sh).
provider "github" {
  owner = var.github_owner
}

# Cloudflare DNS for the gitfacet.com zone, scoped API token (CLOUDFLARE_API_TOKEN).
provider "cloudflare" {
  api_token = var.cloudflare_api_token
  base_url  = var.cloudflare_api_url
}

# Stub kept only for the GoDaddy -> Cloudflare migration. OpenTofu 1.13 refuses to plan while the
# state holds module.dns.restapi_object.record instances whose provider configuration is gone
# ("Provider configuration not present"), even with removed { destroy = false }. Refreshing those
# instances calls the provider, so the stub points at a closed local port instead of GoDaddy: no
# token, no request leaves the machine (proved by step 11 of infra/tests/dry-run.sh). Delete it,
# together with the removed block of main.tf, once the state no longer holds any restapi_object.
provider "restapi" {
  alias = "godaddy"
  uri   = "http://127.0.0.1:9/retired-godaddy"
}
