variable "domain" {
  description = "Sending domain registered in Resend (e.g. gitfacet.com, staging.gitfacet.com). It must be the zone or a name inside it."
  type        = string
}

variable "zone" {
  description = "Cloudflare zone holding the records (e.g. gitfacet.com)."
  type        = string
  validation {
    condition     = length(trimspace(var.zone)) > 0
    error_message = "zone must not be empty."
  }
}

variable "dkim_public_key" {
  description = <<-EOT
    DKIM public key Resend shows for the domain (Domains > <domain> > DNS records, the TXT value of
    resend._domainkey, starting with "p="). Not a secret. Empty: no record is produced (email DNS off).
  EOT
  type        = string
  default     = ""
  nullable    = false
  validation {
    condition     = var.dkim_public_key == "" || startswith(trimspace(var.dkim_public_key), "p=")
    error_message = "dkim_public_key is the TXT value of resend._domainkey and starts with \"p=\"."
  }
}

variable "region" {
  description = "Resend region of the domain (the MX target is feedback-smtp.<region>.amazonses.com)."
  type        = string
  default     = "us-east-1"
  nullable    = false
  validation {
    condition     = contains(["us-east-1", "eu-west-1", "sa-east-1", "ap-northeast-1"], var.region)
    error_message = "region is one of us-east-1, eu-west-1, sa-east-1, ap-northeast-1 (as chosen when adding the domain in Resend)."
  }
}
