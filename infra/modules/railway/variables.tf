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

variable "web_domain" {
  description = "Custom domain for the web app."
  type        = string
}

variable "gateway_domain" {
  description = "Custom domain for the gateway."
  type        = string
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

variable "josh_pool_max_workers" {
  description = "Number of josh-proxy worker processes."
  type        = number
  default     = 4
}

variable "josh_cache_size_mb" {
  description = "Size of the josh cache volume, in MB."
  type        = number
  default     = 20000
}
