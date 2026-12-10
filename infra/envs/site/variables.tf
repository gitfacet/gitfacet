variable "railway_token" {
  description = "Railway workspace token (secret RAILWAY_API_TOKEN). Only used to destroy the former Railway landing service and custom domain (migration to Cloudflare Pages)."
  type        = string
  sensitive   = true
}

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

variable "pages_project_name" {
  description = "Name of the Cloudflare Pages project that serves site/dist (cd-site.yml deploys to it)."
  type        = string
  default     = "gitfacet-site"
  validation {
    condition     = can(regex("^[a-z0-9][a-z0-9-]{0,57}$", var.pages_project_name))
    error_message = "pages_project_name must be 1 to 58 lowercase letters, digits or dashes, starting with a letter or digit."
  }
}

variable "zone" {
  description = "DNS zone."
  type        = string
  default     = "gitfacet.com"
}

variable "site_domain" {
  description = "Canonical public domain of the landing page (site/), the zone apex. www.<site_domain> is redirected to it with a 301 (modules/site-edge)."
  type        = string
  default     = "gitfacet.com"
}
