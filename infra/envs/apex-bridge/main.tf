# Public edge of the apex gitfacet.com: the apex record, the Railway ownership TXT record, www,
# the www -> apex redirect ruleset, the zone settings and the former Cloudflare Pages project.
#
# This root reuses the state of the former landing root (schema "site", see backend.tf) and keeps
# its resource addresses. The apex record (landing-route) is updated in place between two
# positions (var.apex_mode), never removed:
# - "pages" (default): the former Cloudflare Pages project, as before this root;
# - "railway": the custom domain of the web service of production (infra/envs/prod), whose CNAME
#   target and _railway-verify record are read from the production state, never hard-coded.
#
# Production is only read when var.production_state is set. infra/scripts/apex-position.sh sets it
# once it has checked that the production state exists, can be read and has a valid web_domain
# output (terraform_remote_state fails on a state that does not exist). Otherwise:
# - "railway" fails at plan time and changes nothing;
# - "pages" still works: the way back never depends on production. The TXT record is then kept as
#   last applied (var.kept_verification, read from this root's own state), neither deleted nor
#   required.
#
# The apex is proxied in both positions, as Railway documents for a root domain on Cloudflare:
# visitors get the Cloudflare edge certificate, so the switch never waits for Railway to issue
# one. Railway answers Cloudflare with its *.up.railway.app certificate, which the zone SSL mode
# "full" accepts and "strict" refuses (error 526), so the zone stays "full" in both positions:
# the cutover and the rollback change the apex record only (infra/README.md).

data "terraform_remote_state" "prod" {
  count   = var.production_state == null ? 0 : 1
  backend = var.production_state.backend
  config  = var.production_state.config
  # A production state without the output reads as "no web domain yet".
  defaults = { web_domain = null }

  lifecycle {
    postcondition {
      condition     = try(self.outputs.web_domain.domain, var.apex_domain) == var.apex_domain
      error_message = "The web_domain output of infra/envs/prod is not for the apex domain of this root."
    }
  }
}

locals {
  # null until production has been applied (or when apex-position.sh could not read it).
  prod_web = try(data.terraform_remote_state.prod[0].outputs.web_domain, null)
  # "" when production is not read or its output has no target: railway is then refused (outputs.tf).
  railway_target = try(trimspace(local.prod_web.cname_target), "")
  apex_target    = var.apex_mode == "railway" ? local.railway_target : cloudflare_pages_project.landing.subdomain

  # Ownership TXT record: the value from production when it has one, otherwise the record as last
  # applied by this root, otherwise none. Never an empty record.
  verification = try(length(local.prod_web.verification_value) > 0, false) ? {
    name  = try(length(local.prod_web.verification_name) > 0, false) ? local.prod_web.verification_name : "_railway-verify"
    value = local.prod_web.verification_value
    } : (try(length(var.kept_verification.value) > 0, false) ? {
      name  = var.kept_verification.name
      value = var.kept_verification.value
  } : null)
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
  records = merge(
    {
      # Apex CNAME (CNAME flattening). Key kept from the former root: same record, updated in place.
      landing-route = {
        name    = "@"
        type    = "CNAME"
        data    = local.apex_target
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
    },
    # Railway ownership check of the apex, published in both positions once production exists,
    # so that Railway verifies the domain before visitors move.
    local.verification == null ? {} : {
      landing-verify = {
        name = local.verification.name
        type = "TXT"
        data = local.verification.value
      }
    },
  )
}

module "edge" {
  source         = "../../modules/site-edge"
  zone_id        = var.cloudflare_zone_id
  canonical_host = var.apex_domain
  settings       = { ssl = "full" }
}
