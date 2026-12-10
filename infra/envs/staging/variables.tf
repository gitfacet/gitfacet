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

variable "oidc_issuer" {
  description = "Émetteur OIDC (instance Clerk de test, partagée avec la démo)."
  type        = string
  default     = "https://glorious-leech-9328.clerk.accounts.dev"
}

variable "web_domain" {
  description = "Domaine du site."
  type        = string
  default     = "staging.gitfacet.com"
}

variable "gateway_domain" {
  description = "Domaine de la passerelle."
  type        = string
  default     = "git-staging.gitfacet.com"
}

variable "e2e_tenants" {
  description = "Locataires de test (organisation Clerk et compte administrateur)."
  type = map(object({
    organization = string
    email        = string
  }))
  default = {
    tenant-a = { organization = "e2e-tenant-a", email = "e2e-a@gitfacet.test" }
    tenant-b = { organization = "e2e-tenant-b", email = "e2e-b@gitfacet.test" }
  }
}

variable "gateway_image" {
  description = "Image de la passerelle SaaS (référence avec empreinte)."
  type        = string
}

variable "web_image" {
  description = "Image du site, construite depuis web/Dockerfile (référence avec empreinte)."
  type        = string
}

variable "ghcr_pull_username" {
  description = "Compte propriétaire du jeton de tirage (variable GHCR_PULL_USERNAME)."
  type        = string
}

variable "ghcr_pull_token" {
  description = "Jeton classique read:packages (secret GHCR_PULL_TOKEN)."
  type        = string
  sensitive   = true
}

variable "clerk_secret_key" {
  description = "Clé secrète de l'instance Clerk (secret CLERK_SECRET_KEY)."
  type        = string
  sensitive   = true
}

variable "clerk_publishable_key" {
  description = "Clé publique de l'instance Clerk (NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY)."
  type        = string
}

variable "github_app" {
  description = "App GitHub de l'environnement : les cinq secrets écrits par infra/github-app/create-app.sh."
  type = object({
    id             = string
    private_key    = string
    webhook_secret = string
    client_id      = string
    client_secret  = string
  })
  sensitive = true
}

variable "secrets_version" {
  description = "À changer pour renvoyer les variables secrètes à Railway."
  type        = string
  default     = "1"
}
