terraform {
  required_providers {
    railway  = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
  }
}

# Railway workspace token (RAILWAY_API_TOKEN), accepted as-is by both providers.
provider "railway" {
  token = var.railway_token
}

provider "railwayc" {
  token = var.railway_token
}
