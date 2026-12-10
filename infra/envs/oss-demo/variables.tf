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

variable "github_owner" {
  description = "Propriétaire du dépôt GitHub."
  type        = string
  default     = "gitfacet"
}

variable "github_repository" {
  description = "Dépôt GitHub dont on gère environnements et règles."
  type        = string
  default     = "gitfacet"
}

variable "manage_github" {
  description = "false tant qu'INFRA_GITHUB_TOKEN n'existe pas : le module github n'est pas appelé."
  type        = bool
  default     = true
}

variable "demo_domain" {
  description = "Domaine public de la démo."
  type        = string
  default     = "demo.gitfacet.com"
}

variable "demo_github_repo" {
  description = "Dépôt servi par la démo (décision D5)."
  type        = string
}

variable "oidc_issuer" {
  description = "Émetteur OIDC (instance Clerk de test)."
  type        = string
  default     = "https://glorious-leech-9328.clerk.accounts.dev"
}

variable "oidc_org_id" {
  description = "Optional Clerk organization identifier used as an identity-provider defense-in-depth filter (OIDC_ORG_ID). Repository membership is controlled by .org/users.yaml."
  type        = string
  default     = ""
}

variable "org_domain" {
  description = "Optional verified email domain used as an identity-provider defense-in-depth filter (ORG_DOMAIN). Repository membership is controlled by .org/users.yaml."
  type        = string
  default     = ""
}

variable "oidc_max_lifetime_secs" {
  description = "Durée de vie maximale acceptée d'un jeton OIDC, en secondes (SEC-08)."
  type        = string
  default     = "86400"
}
