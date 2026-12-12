terraform {
  required_providers {
    railway  = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
    clerk    = { source = "buildwithdeck/clerk", version = "~> 0.7.3" }
  }
}

# Railway workspace token (RAILWAY_API_TOKEN), accepted as-is by both providers.
provider "railway" {
  token = var.railway_token
}

provider "railwayc" {
  token = var.railway_token
}

# Key read from CLERK_API_KEY (set by infra/scripts/tofu-env.sh from the CLERK_SECRET_KEY of the
# GitHub environment "stress": the gitfacet-stress Clerk application, nothing else).
provider "clerk" {}
