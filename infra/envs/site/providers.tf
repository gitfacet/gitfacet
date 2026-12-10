terraform {
  required_providers {
    railway  = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
    restapi  = { source = "Mastercard/restapi", version = "~> 3.0.0" }
  }
}

# Jeton d'espace de travail Railway (RAILWAY_API_TOKEN), accepté tel quel par les deux fournisseurs.
provider "railway" {
  token = var.railway_token
}

provider "railwayc" {
  token = var.railway_token
}

# DNS GoDaddy, API v3, jeton Bearer.
provider "restapi" {
  alias                 = "godaddy"
  uri                   = var.godaddy_api_url
  bearer_token          = var.godaddy_api_token
  id_attribute          = "recordId"
  write_returns_object  = true
  create_returns_object = true
  rate_limit            = 1
  headers               = { Accept = "application/json", "Content-Type" = "application/json" }
}
