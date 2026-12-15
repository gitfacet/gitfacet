variable "domain" {
  description = "Sending domain registered in Resend (e.g. gitfacet.com). It must be the zone or a name inside it."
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
  description = <<-EOT
    Resend region of the domain, as chosen when adding it (the rsend CNAME target depends on it).
    Only eu-west-1, the region of gitfacet.com, is known here: for another region, read the rsend
    target in Resend and add its code to local.region_code in main.tf.
  EOT
  type        = string
  default     = "eu-west-1"
  nullable    = false
  validation {
    condition     = contains(["eu-west-1"], var.region)
    error_message = "region must be eu-west-1 (the region of gitfacet.com in Resend); add the rsend target of another region to modules/resend first."
  }
}
