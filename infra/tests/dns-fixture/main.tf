# Racine minimale de l'essai à blanc (infra/tests/dry-run.sh) : état local, fournisseur REST
# branché sur le faux GoDaddy de mock-apis.py, appel du vrai module dns.
terraform {
  required_version = ">= 1.11"
  required_providers {
    restapi = { source = "Mastercard/restapi", version = "~> 3.0.0" }
  }
}

variable "godaddy_uri" {
  description = "Adresse du faux GoDaddy (…/v3/domains)."
  type        = string
  default     = "http://127.0.0.1:1/v3/domains"
}

variable "godaddy_api_token" {
  description = "Jeton factice : le faux service exige seulement la présence de l'en-tête."
  type        = string
  default     = "dry-run"
  sensitive   = true
}

variable "zone" {
  type    = string
  default = "dryrun.test"
}

variable "records" {
  type = map(object({
    name = string
    type = string
    data = string
    ttl  = optional(number, 600)
  }))
  default = {}
}

provider "restapi" {
  alias                 = "godaddy"
  uri                   = var.godaddy_uri
  bearer_token          = var.godaddy_api_token
  id_attribute          = "recordId"
  write_returns_object  = true
  create_returns_object = true
  headers               = { Accept = "application/json", "Content-Type" = "application/json" }
}

module "dns" {
  source    = "../../modules/dns"
  providers = { restapi.godaddy = restapi.godaddy }
  zone      = var.zone
  records   = var.records
}

output "record_ids" {
  value = module.dns.record_ids
}
