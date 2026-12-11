# Public apex gitfacet.com, bridged to a Railway service until infra/envs/prod takes it over.
#
# This root reuses the state of the former landing root (schema "site", see backend.tf) and keeps
# its resource addresses, so that:
# - the apex record (landing-route) is updated in place between its two positions (var.apex_mode,
#   no window without a record): "railway" (the Railway service) or "pages" (the Cloudflare Pages
#   project, as before this root); both stay proxied by Cloudflare;
# - the Railway ownership TXT record (landing-verify) is managed in both positions, so that Railway
#   can verify the domain before the apex moves (rehearsal, infra/README.md);
# - everything else stays exactly as the former root left it: www placeholder record, www -> apex
#   redirect ruleset, zone settings, and the Cloudflare Pages project gitfacet-site with its custom
#   domain, kept as the rollback path (infra/README.md, "Public apex bridge").
#
# Proxied in both positions, as Railway documents for a root domain on Cloudflare: visitors get the
# Cloudflare edge certificate that already covers gitfacet.com, so the switch never waits for
# Railway to issue a certificate. Railway routes the domain as soon as the TXT record has verified
# it, and serves its *.up.railway.app certificate to Cloudflare, which SSL mode "full" accepts and
# "strict" refuses (error 526). The zone SSL mode therefore follows the position: "full" for
# railway, "strict" for pages (unchanged from the former root).
locals {
  apex = {
    railway = { target = var.railway_target, ssl = "full" }
    pages   = { target = cloudflare_pages_project.landing.subdomain, ssl = "strict" }
  }[var.apex_mode]
}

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
      data    = local.apex.target
      ttl     = 1
      proxied = true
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
  settings       = { ssl = local.apex.ssl }
}
