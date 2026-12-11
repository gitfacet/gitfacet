# Public apex gitfacet.com, bridged to a Railway service until infra/envs/prod takes it over.
#
# This root reuses the state of the former landing root (schema "site", see backend.tf) and keeps
# its resource addresses, so that:
# - the apex record (landing-route) is updated in place from the proxied CNAME to the Cloudflare
#   Pages project to a DNS-only CNAME to the Railway service (no window without a record);
# - the Railway ownership TXT record (landing-verify) is created;
# - everything else stays exactly as the former root left it: www placeholder record, www -> apex
#   redirect ruleset, zone settings, and the Cloudflare Pages project gitfacet-site with its custom
#   domain, kept as the rollback path (infra/README.md, "Public apex bridge").
#
# DNS only: Railway must see the real requests to validate the domain and issue its certificate.

# Former landing page project, kept untouched as the rollback target: never modified, never
# destroyed by this root.
resource "cloudflare_pages_project" "landing" {
  account_id        = var.cloudflare_account_id
  name              = var.pages_project_name
  production_branch = "main"

  lifecycle {
    prevent_destroy = true
    ignore_changes  = all
  }
}

resource "cloudflare_pages_domain" "landing" {
  account_id   = var.cloudflare_account_id
  project_name = cloudflare_pages_project.landing.name
  name         = var.apex_domain

  lifecycle {
    prevent_destroy = true
    ignore_changes  = all
  }
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = {
    # Apex CNAME (CNAME flattening). Key kept from the former root: same record, updated in place.
    landing-route = {
      name    = "@"
      type    = "CNAME"
      data    = var.apex_target
      ttl     = 1
      proxied = var.apex_proxied
    }
    # Railway domain ownership check for the apex.
    landing-verify = {
      name = "_railway-verify"
      type = "TXT"
      data = var.railway_verification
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
  canonical_host = var.apex_domain
}
