variable "active" {
  description = "true while a load-test run needs the OIDC service and gateway; false removes both."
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

variable "oidc_subdomain" {
  description = "Fixed subdomain of up.railway.app for the ephemeral OIDC service."
  type        = string
  default     = "gitfacet-stress-oidc"
}

variable "oidc_image" {
  description = "Pinned Python image serving the ephemeral OIDC discovery and JWKS endpoints."
  type        = string
  default     = "docker.io/library/python:3.12-alpine@sha256:fbf2c61c22a913e496b04e7cba07834d2b927f92970b5d2b68fdb1f648773474"
}

variable "oidc_jwks_json" {
  description = "Public JWKS generated for this stress run."
  type        = string
  default     = "{\"keys\":[]}"
}

variable "gateway_subdomain" {
  description = "Fixed subdomain of up.railway.app for the gateway."
  type        = string
  default     = "gitfacet-stress-gateway"
}

variable "gateway_image" {
  description = "Open-source gateway image built by stress.yml from dist/, pinned by digest."
  type        = string
  default     = ""
}

variable "gateway_memory_bytes" {
  description = "Memory limit of the gateway (4 GiB)."
  type        = number
  default     = 4294967296
}

variable "gateway_vcpus" {
  description = "vCPU limit of the gateway, fixed so that runs stay comparable."
  type        = number
  default     = 4
}

variable "fixture_repo" {
  description = "GitHub repository holding the synthetic dataset, reset by each run."
  type        = string
  default     = "gitfacet/stress-fixture"
}

variable "fixture_token" {
  description = "Token with read and write access to fixture_repo only (secret STRESS_FIXTURE_TOKEN)."
  type        = string
  sensitive   = true
  default     = ""
}

variable "ghcr_pull_username" {
  description = "GitHub account owning the token used to pull private images."
  type        = string
  default     = ""
}

variable "ghcr_pull_token" {
  description = "Classic read:packages token used to pull private images (secret GHCR_PULL_TOKEN)."
  type        = string
  sensitive   = true
  default     = ""
}
