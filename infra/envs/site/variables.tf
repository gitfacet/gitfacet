variable "railway_token" {
  description = "Jeton d'espace de travail Railway (secret RAILWAY_API_TOKEN)."
  type        = string
  sensitive   = true
}

variable "godaddy_api_token" {
  description = "Jeton GoDaddy API v3 (secret GODADDY_API_TOKEN)."
  type        = string
  sensitive   = true
}

variable "godaddy_api_url" {
  description = "Base de l'API DNS GoDaddy v3."
  type        = string
  default     = "https://api.godaddy.com/v3/domains"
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
  description = "Domaine public de la landing (site/). La racine gitfacet.com y est redirigée côté GoDaddy, hors IaC."
  type        = string
  default     = "www.gitfacet.com"
}
