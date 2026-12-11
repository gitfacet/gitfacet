variable "cloudflare_api_token" {
  description = "Cloudflare API token (secret CLOUDFLARE_API_TOKEN): Cloudflare Pages on the account, DNS, zone settings and dynamic redirects on the zone."
  type        = string
  sensitive   = true
}

variable "cloudflare_api_url" {
  description = "Base URL of the Cloudflare v4 API."
  type        = string
  default     = "https://api.cloudflare.com/client/v4"
}

variable "cloudflare_account_id" {
  description = "Cloudflare account identifier that owns the Pages project (repository variable CLOUDFLARE_ACCOUNT_ID)."
  type        = string
  validation {
    condition     = can(regex("^[0-9a-f]{32}$", var.cloudflare_account_id))
    error_message = "cloudflare_account_id must be a Cloudflare account identifier (32 lowercase hexadecimal characters)."
  }
}

variable "cloudflare_zone_id" {
  description = "Cloudflare zone identifier of gitfacet.com (repository variable CLOUDFLARE_ZONE_ID)."
  type        = string
}

variable "zone" {
  description = "DNS zone."
  type        = string
  default     = "gitfacet.com"
}

variable "apex_domain" {
  description = "Public apex domain. www.<apex_domain> is redirected to it with a 301 (modules/site-edge)."
  type        = string
  default     = "gitfacet.com"
}

variable "pages_project_name" {
  description = "Former Cloudflare Pages project of the landing page, kept as the rollback target."
  type        = string
  default     = "gitfacet-site"
}

variable "apex_mode" {
  description = "Position of the apex: pages (default, the former Cloudflare Pages site) or railway (the web service of production). Resolved by infra/scripts/apex-position.sh from the apex_mode input of infra-ci.yml (keep = the position recorded in this root's state)."
  type        = string
  default     = "pages"
  validation {
    condition     = contains(["pages", "railway"], var.apex_mode)
    error_message = "apex_mode must be pages or railway."
  }
}

variable "production_state" {
  description = "Where to read the production state (its web_domain output), or null while production has no state. Set by infra-ci.yml from infra/scripts/apex-position.sh ({\"backend\": \"pg\", \"config\": {\"schema_name\": \"prod\"}}); the dry run uses a local file."
  type = object({
    backend = string
    config  = map(string)
  })
  default = null
}

variable "kept_verification" {
  description = "The _railway-verify TXT record as last applied by this root ({name, value}), or null. Set by infra-ci.yml from infra/scripts/apex-position.sh; used only when production is not read or has no verification value, so that a pages apply never deletes the record."
  type = object({
    name  = string
    value = string
  })
  default = null
}
