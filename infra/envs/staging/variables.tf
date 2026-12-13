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
  description = "OIDC issuer (dedicated GitFacet Staging Clerk Production instance)."
  type        = string
  default     = "https://clerk.staging.gitfacet.com"
}

variable "clerk_dns_records" {
  description = "The five CNAMEs of the staging Clerk instance, copied once from the Clerk dashboard. Clerk requires them DNS only (proxied = false)."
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

variable "web_domain" {
  description = "Web app domain."
  type        = string
  default     = "staging.gitfacet.com"
}

variable "gateway_domain" {
  description = "Gateway domain."
  type        = string
  default     = "git-staging.gitfacet.com"
}

variable "e2e_tenants_enabled" {
  description = "Create the e2e_tenants in Clerk. True when repository variable STAGING_E2E_ENABLED or STAGING_E2E_TENANTS_ENABLED is \"true\" (set by cd-saas.yml and infra-ci.yml); false otherwise, which also deletes test tenants created earlier."
  type        = bool
  default     = false
}

variable "e2e_tenants" {
  description = "Test tenants (Clerk organization and admin account)."
  type = map(object({
    organization = string
    email        = string
  }))
  default = {
    tenant-a = { organization = "e2e-tenant-a", email = "e2e-a@gitfacet.test" }
    tenant-b = { organization = "e2e-tenant-b", email = "e2e-b@gitfacet.test" }
  }
}

variable "otel_exporter_otlp_endpoint" {
  description = "Optional Grafana Cloud OTLP/HTTP endpoint for the SaaS gateway (GitHub environment variable). Empty disables export."
  type        = string
  default     = ""
  nullable    = false
}

variable "otel_exporter_otlp_headers" {
  description = "Optional Grafana Cloud OTLP authorization header (GitHub environment secret)."
  type        = string
  sensitive   = true
  default     = ""
  nullable    = false
}

variable "otel_traces_sampler_arg" {
  description = "Fraction of SaaS gateway traces to export."
  type        = string
  default     = "1"
  nullable    = false
}

variable "otel_exporter_otlp_compression" {
  description = "Compression for SaaS gateway OTLP exports."
  type        = string
  default     = "gzip"
  nullable    = false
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
  default     = "2"
}

variable "web_cdn_enabled" {
  description = "Railway CDN (edge cache) in front of the web service (build assets only). false switches it off (change the default here, or TF_VAR_web_cdn_enabled=false)."
  type        = bool
  default     = true
  nullable    = false
}
