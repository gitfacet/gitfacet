terraform {
  required_version = ">= 1.11"
  required_providers {
    railway  = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
    random   = { source = "hashicorp/random", version = "~> 3.9" }
  }
}
