terraform {
  required_providers {
    # Railway providers: migration only (see the removed block of main.tf). They destroy the
    # former landing service and custom domain, and read the forgotten project.
    railway    = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc   = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
    cloudflare = { source = "cloudflare/cloudflare", version = "~> 5.0" }
  }
}

# Railway workspace token (RAILWAY_API_TOKEN), accepted as-is by both providers.
provider "railway" {
  token = var.railway_token
}

provider "railwayc" {
  token = var.railway_token
}

# Cloudflare Pages (account) and DNS, zone settings and redirect rule (zone gitfacet.com), API
# token CLOUDFLARE_API_TOKEN.
provider "cloudflare" {
  api_token = var.cloudflare_api_token
  base_url  = var.cloudflare_api_url
}
