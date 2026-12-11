variable "railway_token" {
  description = "Railway workspace token (secret RAILWAY_API_TOKEN)."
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
  description = "Railway workspace ID ('Git Facet')."
  type        = string
  default     = "0bd3c23c-5f19-401e-9671-801c378e8e30"
}

variable "zone" {
  description = "DNS zone."
  type        = string
  default     = "gitfacet.com"
}

variable "github_owner" {
  description = "GitHub repository owner."
  type        = string
  default     = "gitfacet"
}

variable "github_repository" {
  description = "GitHub repository whose environments and rulesets are managed."
  type        = string
  default     = "gitfacet"
}

variable "manage_github" {
  description = "false while INFRA_GITHUB_TOKEN is unset: skips calling the github module."
  type        = bool
  default     = true
}

variable "oidc_issuer" {
  description = "OIDC issuer (production Clerk instance, decision D4)."
  type        = string
  default     = "https://clerk.gitfacet.com"
}

variable "web_domain" {
  description = "Canonical public domain for the unified Next.js web application (web/)."
  type        = string
  default     = "gitfacet.com"
}

variable "gateway_domain" {
  description = "Gateway domain."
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
  description = "Numeric GitHub user IDs of production deployment reviewers."
  type        = list(number)
  default     = []
}

variable "gateway_image" {
  description = "SaaS gateway image (digest-pinned reference)."
  type        = string
}

variable "web_image" {
  description = "Web app image, built from web/Dockerfile (digest-pinned reference)."
  type        = string
}

variable "ghcr_pull_username" {
  description = "GitHub account owning the pull token (variable GHCR_PULL_USERNAME)."
  type        = string
}

variable "ghcr_pull_token" {
  description = "Classic read:packages token (secret GHCR_PULL_TOKEN)."
  type        = string
  sensitive   = true
}

variable "clerk_secret_key" {
  description = "Clerk instance secret key (secret CLERK_SECRET_KEY)."
  type        = string
  sensitive   = true
}

variable "clerk_publishable_key" {
  description = "Clerk instance publishable key (NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY)."
  type        = string
}

variable "github_app" {
  description = "Environment GitHub App values written by infra/github-app/create-app.sh."
  type = object({
    id             = string
    slug           = string
    private_key    = string
    webhook_secret = string
    client_id      = string
    client_secret  = string
  })
  sensitive = true
}

variable "secrets_version" {
  description = "Bump to re-send secret variables to Railway."
  type        = string
  default     = "1"
}

variable "web_cdn_enabled" {
  description = "Railway CDN (edge cache) in front of the web service (build assets only). false switches it off (change the default here, or TF_VAR_web_cdn_enabled=false)."
  type        = bool
  default     = true
  nullable    = false
}
