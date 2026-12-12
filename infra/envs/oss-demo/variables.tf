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

variable "demo_domain" {
  description = "Public domain of the demo."
  type        = string
  default     = "demo.gitfacet.com"
}

variable "demo_github_repo" {
  description = "Repository served by the demo (decision D5)."
  type        = string
}

variable "oidc_issuer" {
  description = "OIDC issuer (Clerk dev instance by default; override via DEMO_OIDC_ISSUER to e.g. https://clerk.demo.gitfacet.com for a dedicated Clerk Production instance)."
  type        = string
  default     = "https://glorious-leech-9328.clerk.accounts.dev"
}

variable "clerk_dns_records" {
  description = "Optional five CNAMEs of a dedicated demo Clerk Production instance. Clerk requires them DNS only (proxied = false)."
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
  description = "Maximum accepted OIDC token lifetime, in seconds (SEC-08)."
  type        = string
  default     = "86400"
}

variable "gateway_image" {
  description = "Open-source gateway image built from dist/release, pinned by digest (ghcr.io/gitfacet/gitfacet-gateway-oss@sha256:…)."
  type        = string
}

variable "ghcr_pull_username" {
  description = "GitHub account owning the token used to pull private images (repository variable GHCR_PULL_USERNAME)."
  type        = string
}

variable "ghcr_pull_token" {
  description = "Classic read:packages token used to pull private images (secret GHCR_PULL_TOKEN)."
  type        = string
  sensitive   = true
}

variable "demo_github_token" {
  description = "GITHUB_TOKEN of the demo gateway (secret DEMO_GITHUB_TOKEN). Empty = keep the value set in Railway."
  type        = string
  sensitive   = true
  default     = ""
}
