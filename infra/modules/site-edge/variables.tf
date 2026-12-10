variable "zone_id" {
  description = "Cloudflare zone identifier (32 hexadecimal characters)."
  type        = string
  validation {
    condition     = can(regex("^[0-9a-f]{32}$", var.zone_id))
    error_message = "zone_id must be a Cloudflare zone identifier (32 lowercase hexadecimal characters)."
  }
}

variable "canonical_host" {
  description = "Canonical host of the site (e.g. gitfacet.com): www.<canonical_host> is redirected to it."
  type        = string
}

variable "redirect_status_code" {
  description = "HTTP status of the www redirect."
  type        = number
  default     = 301
  validation {
    condition     = contains([301, 302, 307, 308], var.redirect_status_code)
    error_message = "redirect_status_code must be 301, 302, 307 or 308."
  }
}

variable "settings" {
  description = "Zone-wide settings: SSL mode, HTTP to HTTPS, minimum TLS version."
  type = object({
    ssl              = optional(string, "strict")
    always_use_https = optional(string, "on")
    min_tls_version  = optional(string, "1.2")
  })
  default = {}
  validation {
    condition     = contains(["full", "strict"], var.settings.ssl)
    error_message = "settings.ssl must be full or strict: Cloudflare must reach the origin over HTTPS."
  }
}
