variable "railway_token" {
  description = "Jeton d'espace de travail Railway (secret RAILWAY_API_TOKEN)."
  type        = string
  sensitive   = true
}

variable "cloudflare_api_token" {
  description = "Cloudflare API token scoped to the zone (secret CLOUDFLARE_API_TOKEN)."
  type        = string
  sensitive   = true
}

variable "cloudflare_api_url" {
  description = "Base URL of the Cloudflare v4 API."
  type        = string
  default     = "https://api.cloudflare.com/client/v4"
}

variable "cloudflare_zone_id" {
  description = "Cloudflare zone identifier of gitfacet.com (repository variable CLOUDFLARE_ZONE_ID)."
  type        = string
}

variable "workspace_id" {
  description = "Espace de travail Railway « Git Facet »."
  type        = string
  default     = "0bd3c23c-5f19-401e-9671-801c378e8e30"
}

variable "zone" {
  description = "Zone DNS."
  type        = string
  default     = "gitfacet.com"
}

variable "site_domain" {
  description = "Canonical public domain of the landing page (site/), the zone apex. www.<site_domain> is redirected to it with a 301 (modules/site-edge)."
  type        = string
  default     = "gitfacet.com"
}
