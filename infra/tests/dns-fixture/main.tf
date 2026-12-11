# Minimal root for the dry run (infra/tests/dry-run.sh): local state, cloudflare provider
# pointed at the fake Cloudflare of mock-apis.py, calls the real dns and public-domain edge modules.
terraform {
  required_version = ">= 1.11"
  required_providers {
    cloudflare = { source = "cloudflare/cloudflare", version = "~> 5.0" }
  }
}

variable "cloudflare_api_url" {
  description = "Address of the fake Cloudflare (…/client/v4)."
  type        = string
  default     = "http://127.0.0.1:1/client/v4"
}

variable "cloudflare_api_token" {
  description = "Dummy token: the fake service only checks that the header is present."
  type        = string
  default     = "dry-run-token-0000000000000000000000000000"
  sensitive   = true
}

variable "zone_id" {
  type    = string
  default = "0123456789abcdef0123456789abcdef"
}

variable "zone" {
  type    = string
  default = "dryrun.test"
}

variable "records" {
  type = map(object({
    name    = string
    type    = string
    data    = string
    ttl     = optional(number, 1)
    proxied = optional(bool, false)
  }))
  default = {}
}

variable "manage_edge" {
  description = "Also apply the public-domain edge module (www redirect ruleset and zone settings)."
  type        = bool
  default     = false
}

provider "cloudflare" {
  api_token = var.cloudflare_api_token
  base_url  = var.cloudflare_api_url
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.zone_id
  zone    = var.zone
  records = var.records
}

module "edge" {
  count          = var.manage_edge ? 1 : 0
  source         = "../../modules/site-edge"
  zone_id        = var.zone_id
  canonical_host = var.zone
}

output "record_ids" {
  value = module.dns.record_ids
}

output "ruleset_id" {
  value = one(module.edge[*].ruleset_id)
}
