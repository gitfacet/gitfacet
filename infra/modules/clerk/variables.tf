variable "env_name" {
  description = "Short environment name (oss-demo, staging, production)."
  type        = string
}

variable "gateway_public_url" {
  description = "Public URL of the gateway: audience (aud) of the Git JWT template."
  type        = string
}

variable "manage_instance_settings" {
  description = "Enable organizations on the instance. Only one root per Clerk instance."
  type        = bool
  default     = false
}

variable "jwt_template_name" {
  description = "Name of the Git JWT template; null = no template."
  type        = string
  default     = null
}

variable "e2e_tenants" {
  description = "Test tenants: organization and passwordless admin account for the organization."
  type = map(object({
    organization = string
    email        = string
  }))
  default = {}
}
