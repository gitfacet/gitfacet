variable "active" {
  description = "true while a load-test run needs the gateway; false removes it (stress.yml sets both)."
  type        = bool
  default     = false
  nullable    = false
}

variable "railway_token" {
  description = "Railway workspace token (secret RAILWAY_API_TOKEN)."
  type        = string
  sensitive   = true
}

variable "workspace_id" {
  description = "Railway workspace ID ('Git Facet')."
  type        = string
  default     = "0bd3c23c-5f19-401e-9671-801c378e8e30"
}

variable "oidc_issuer" {
  description = "Issuer of the gitfacet-stress Clerk application (variable OIDC_ISSUER of the GitHub environment stress). No default: never another application's."
  type        = string
}

variable "gateway_subdomain" {
  description = "Fixed subdomain of up.railway.app for the gateway."
  type        = string
  default     = "gitfacet-stress-gateway"
}

variable "gateway_image" {
  description = "Open-source gateway image built by stress.yml from dist/, pinned by digest. Unused while active = false."
  type        = string
  default     = ""
}

variable "gateway_memory_bytes" {
  description = "Memory limit of the gateway (4 GiB, as the instance stress-tested on Dec 11, 2026)."
  type        = number
  default     = 4294967296
}

variable "gateway_vcpus" {
  description = "vCPU limit of the gateway, fixed so that runs stay comparable."
  type        = number
  default     = 4
}

variable "identity_count" {
  description = "Number of identities u01..uNN of the synthetic repository (gen-repo.py, large profile: 24)."
  type        = number
  default     = 24
}

variable "fixture_repo" {
  description = "GitHub repository (owner/name) holding the synthetic dataset, reset by each run. Never a real repository."
  type        = string
  default     = "gitfacet/stress-fixture"
}

variable "fixture_token" {
  description = "Token with read and write access to fixture_repo only (secret STRESS_FIXTURE_TOKEN). Unused while active = false."
  type        = string
  sensitive   = true
  default     = ""
}

variable "ghcr_pull_username" {
  description = "GitHub account owning the token used to pull private images (repository variable GHCR_PULL_USERNAME)."
  type        = string
  default     = ""
}

variable "ghcr_pull_token" {
  description = "Classic read:packages token used to pull private images (secret GHCR_PULL_TOKEN)."
  type        = string
  sensitive   = true
  default     = ""
}
