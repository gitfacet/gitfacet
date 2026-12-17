variable "environment_id" {
  description = "Target Railway environment ID."
  type        = string
}

variable "gateway_image" {
  description = "Gateway image, preferably pinned by digest (ghcr.io/gitfacet/gitfacet-gateway-saas@sha256:…)."
  type        = string
}

variable "web_image" {
  description = "Web app image, built from web/Dockerfile (ghcr.io/gitfacet/gitfacet-web@sha256:…)."
  type        = string
}

variable "ghcr_pull_username" {
  description = "GitHub account owning the token used to pull private images."
  type        = string
}

variable "ghcr_pull_token" {
  description = "Classic read:packages token used to pull private images."
  type        = string
  sensitive   = true
}

variable "domain_mode" {
  description = "custom: web_domain and gateway_domain are our own domains (DNS records in output dns_records). railway: they are subdomains of up.railway.app, with no DNS records."
  type        = string
  default     = "custom"
  nullable    = false
  validation {
    condition     = contains(["custom", "railway"], var.domain_mode)
    error_message = "domain_mode must be custom or railway."
  }
}

variable "web_domain" {
  description = "Domain of the web app: a custom domain, or the subdomain of up.railway.app when domain_mode = railway."
  type        = string
}

variable "gateway_domain" {
  description = "Domain of the gateway: a custom domain, or the subdomain of up.railway.app when domain_mode = railway."
  type        = string
}

variable "otel_exporter_otlp_endpoint" {
  description = "Optional Grafana Cloud OTLP/HTTP endpoint for the SaaS gateway. Empty disables export."
  type        = string
  default     = ""
  nullable    = false
}

variable "otel_exporter_otlp_headers" {
  description = "Optional OTLP headers for the SaaS gateway, such as Grafana Cloud authorization. Never logged."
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

variable "gateway_variables" {
  description = "Non-secret variables for the gateway."
  type        = map(string)
  default     = {}
}

variable "web_variables" {
  description = "Non-secret variables for the web app."
  type        = map(string)
  default     = {}
}

variable "gateway_secret_variables" {
  description = "Secret variables for the gateway (never written to state)."
  type        = map(string)
  default     = {}
  sensitive   = true
}

variable "web_secret_variables" {
  description = "Secret variables for the web app (never written to state)."
  type        = map(string)
  default     = {}
  sensitive   = true
}

variable "secrets_version" {
  description = "Bump to re-send secret variables to Railway."
  type        = string
  default     = "1"
}

variable "web_migrate_command" {
  description = "Pre-deploy command for the web app: Postgres migrations via web/db/migrate.mjs, bundled in the image built from web/Dockerfile."
  type        = list(string)
  default     = ["node db/migrate.mjs"]
}

variable "web_cdn_enabled" {
  description = "Railway CDN (edge cache) in front of the web service: build assets only, never HTML or API answers. false switches it off on Railway."
  type        = bool
  default     = true
  nullable    = false
}

variable "gateway_cache_size_mb" {
  description = "Size of the gateway_cache volume, in MB."
  type        = number
  default     = 20000
}

variable "gateway_cache_volume_name" {
  description = "Railway volume name for the gateway_cache (mounted at /cache, with gateway_cache under /cache/gateway_cache and reference repositories under /cache/reference)."
  type        = string
  default     = "git-acl-cache"
  nullable    = false
  validation {
    condition     = can(regex("^[a-z0-9][a-z0-9-]{0,62}$", var.gateway_cache_volume_name)) && var.gateway_cache_volume_name != "postgres-volume"
    error_message = "gateway_cache_volume_name must be a valid lowercase Railway volume name and not postgres-volume."
  }
}

variable "legacy_josh_cache_volume_name" {
  description = "Transitional legacy josh_cache volume name kept during the two-step unmount cutover to gateway_cache; empty disables the resource."
  type        = string
  default     = ""
  nullable    = false
  validation {
    condition     = var.legacy_josh_cache_volume_name == "" || (can(regex("^[a-z0-9][a-z0-9-]{0,62}$", var.legacy_josh_cache_volume_name)) && var.legacy_josh_cache_volume_name != "postgres-volume")
    error_message = "legacy_josh_cache_volume_name must be empty or a valid lowercase Railway volume name (not postgres-volume)."
  }
}

variable "gateway_memory_bytes" {
  description = "Memory limit of the gateway container, in bytes; null keeps Railway's plan limit."
  type        = number
  default     = null
}
