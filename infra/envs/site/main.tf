# Static Astro landing page (site/) on Cloudflare Pages: project gitfacet-site, filled by
# `wrangler pages deploy site/dist` (cd-site.yml). Canonical address: https://gitfacet.com, the
# zone apex, a proxied CNAME to <project>.pages.dev covered by the Cloudflare edge certificate of
# gitfacet.com and *.gitfacet.com. https://www.gitfacet.com answers a 301 to it from the
# Cloudflare edge (proxied placeholder record + Single Redirect rule, modules/site-edge).
#
# The landing page used to run on Railway (project gitfacet-site, service landing, custom domain
# gitfacet.com). Its service and custom domain are no longer declared: the next apply destroys
# them on Railway. The project itself is only forgotten (removed block below) and stays in the
# Railway workspace until it is deleted by hand.

resource "cloudflare_pages_project" "landing" {
  account_id        = var.cloudflare_account_id
  name              = var.pages_project_name
  production_branch = "main"
}

# Custom domain of the Pages project: Cloudflare serves the project on the apex once the proxied
# CNAME below points at <project>.pages.dev.
resource "cloudflare_pages_domain" "landing" {
  account_id   = var.cloudflare_account_id
  project_name = cloudflare_pages_project.landing.name
  name         = var.site_domain
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = {
    # Apex CNAME (CNAME flattening), proxied: the Cloudflare edge terminates TLS and forwards the
    # requests to Pages. The subdomain is <project>.pages.dev, or a suffixed variant if that name
    # was already taken: it is read from the project rather than rebuilt here.
    landing-route = {
      name    = "@"
      type    = "CNAME"
      data    = cloudflare_pages_project.landing.subdomain
      ttl     = 1
      proxied = true
    }
    # Placeholder address (RFC 6666 discard prefix): www only exists so that the Cloudflare proxy
    # receives its requests and answers the redirect; nothing is ever sent to 100::.
    landing-www = {
      name    = "www"
      type    = "AAAA"
      data    = "100::"
      ttl     = 1
      proxied = true
    }
  }
}

module "edge" {
  source         = "../../modules/site-edge"
  zone_id        = var.cloudflare_zone_id
  canonical_host = var.site_domain
}

# Migration from Railway to Cloudflare Pages: the Railway project is dropped from the state
# without being destroyed (it was created with prevent_destroy). Its service and custom domain are
# destroyed by the same apply, which is why the railway and railwayc providers stay configured
# (providers.tf). Delete this block, both Railway providers and their lock file entries once the
# state no longer holds any railway_* resource.
removed {
  from = railway_project.this
  lifecycle {
    destroy = false
  }
}
