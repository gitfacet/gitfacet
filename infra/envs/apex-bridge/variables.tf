variable "cloudflare_api_token" {
  description = "Cloudflare API token (secret CLOUDFLARE_API_TOKEN): Cloudflare Pages on the account, DNS, zone settings and dynamic redirects on the zone."
  type        = string
  sensitive   = true
}

variable "cloudflare_api_url" {
  description = "Base URL of the Cloudflare v4 API."
  type        = string
  default     = "https://api.cloudflare.com/client/v4"
}

variable "cloudflare_account_id" {
  description = "Cloudflare account identifier that owns the Pages project (repository variable CLOUDFLARE_ACCOUNT_ID)."
  type        = string
  validation {
    condition     = can(regex("^[0-9a-f]{32}$", var.cloudflare_account_id))
    error_message = "cloudflare_account_id must be a Cloudflare account identifier (32 lowercase hexadecimal characters)."
  }
}

variable "cloudflare_zone_id" {
  description = "Cloudflare zone identifier of gitfacet.com (repository variable CLOUDFLARE_ZONE_ID)."
  type        = string
}

variable "zone" {
  description = "DNS zone."
  type        = string
  default     = "gitfacet.com"
}

variable "apex_domain" {
  description = "Public apex domain. www.<apex_domain> is redirected to it with a 301 (modules/site-edge)."
  type        = string
  default     = "gitfacet.com"
}

variable "pages_project_name" {
  description = "Former Cloudflare Pages project of the landing page, kept as the rollback target."
  type        = string
  default     = "gitfacet-site"
}

variable "apex_mode" {
  description = "Position of the apex: railway (the Railway service, the desired state) or pages (the former Cloudflare Pages project, as before this root). Chosen by the apex_mode input of a manual infra-ci.yml dispatch."
  type        = string
  default     = "railway"
  validation {
    condition     = contains(["railway", "pages"], var.apex_mode)
    error_message = "apex_mode must be railway or pages."
  }
}

variable "railway_target" {
  description = "CNAME target given by Railway for the gitfacet.com custom domain (apex_mode = railway)."
  type        = string
  default     = "kwcn3rg7.up.railway.app"
  validation {
    condition     = can(regex("^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$", var.railway_target))
    error_message = "railway_target must be a lowercase host name such as abcd1234.up.railway.app."
  }
}

variable "railway_verification" {
  description = "Content of the _railway-verify TXT record that proves ownership of the apex to Railway (public DNS data)."
  type        = string
  default     = "railway-verify=594c93dbaf4c20653001e69f28c3759c3c7b655ceb51f7bb64be4400e8f44853"
  validation {
    condition     = can(regex("^railway-verify=[0-9a-f]{64}$", var.railway_verification))
    error_message = "railway_verification must look like railway-verify=<64 hexadecimal characters>."
  }
}
