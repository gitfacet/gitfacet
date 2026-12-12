# Minimal root for the dry run (infra/tests/dry-run.sh): the real modules/railway with
# domain_mode = "railway" and a gateway memory limit, planned without refresh against an empty
# local state (no request leaves the machine). The custom-domain mode is covered by the staging and
# prod plans of the dry run.
terraform {
  required_version = ">= 1.11"
  required_providers {
    railway  = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
    random   = { source = "hashicorp/random", version = "~> 3.9" }
  }
}

provider "railway" {
  token = "dry-run"
}

provider "railwayc" {
  token = "dry-run"
}

module "railway" {
  source               = "../../modules/railway"
  providers            = { railway = railway, railwayc = railwayc }
  environment_id       = "00000000-0000-0000-0000-000000000000"
  gateway_image        = "ghcr.io/gitfacet/gitfacet-gateway-saas@sha256:4444444444444444444444444444444444444444444444444444444444444444"
  web_image            = "ghcr.io/gitfacet/gitfacet-web@sha256:5555555555555555555555555555555555555555555555555555555555555555"
  ghcr_pull_username   = "dry-run"
  ghcr_pull_token      = "dry-run"
  domain_mode          = "railway"
  web_domain           = "gitfacet-fixture-web"
  gateway_domain       = "gitfacet-fixture-git"
  gateway_memory_bytes = 2147483648
}

output "dns_records" {
  value = module.railway.dns_records
}

output "web_domain" {
  value = module.railway.web_domain
}
