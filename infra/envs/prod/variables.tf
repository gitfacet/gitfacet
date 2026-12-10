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
  description = "Émetteur OIDC (instance Clerk de production, décision D4)."
  type        = string
  default     = "https://clerk.gitfacet.com"
}

variable "web_domain" {
  description = "Domaine de l'application web (web/). app.gitfacet.com; the landing page site/ is on the gitfacet.com apex (infra/envs/site)."
  type        = string
  default     = "app.gitfacet.com"
}

variable "gateway_domain" {
  description = "Domaine de la passerelle."
  type        = string
  default     = "git.gitfacet.com"
}

variable "clerk_dns_records" {
  description = "The five CNAMEs of the production Clerk instance, copied once from the Clerk dashboard. Clerk requires them DNS only (proxied = false)."
  type = map(object({
    name    = string
    type    = string
    data    = string
    ttl     = optional(number, 1)
    proxied = optional(bool, false)
  }))
  default = {}
  validation {
    condition     = alltrue([for r in values(var.clerk_dns_records) : !r.proxied])
    error_message = "Clerk records must stay DNS only (proxied = false)."
  }
}

variable "reviewer_user_ids" {
  description = "Identifiants GitHub numériques des personnes qui valident la production."
  type        = list(number)
  default     = []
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
