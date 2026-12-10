# Landing statique Astro (site/) : projet gitfacet-site, service landing alimenté par `railway up`
# (cd-site.yml). Canonical address: https://gitfacet.com (zone apex, CNAME flattening, DNS only so
# that Railway issues the TLS certificate itself). https://www.gitfacet.com answers a 301 to it from
# the Cloudflare edge (proxied placeholder record + Single Redirect rule, modules/site-edge).

resource "railway_project" "this" {
  name                     = "gitfacet-site"
  workspace_id             = var.workspace_id
  default_environment_name = "production"
  lifecycle {
    prevent_destroy = true
  }
}

resource "railway_service" "landing" {
  environment_id = railway_project.this.default_environment_id
  name           = "landing"
  source         = { empty = {} }
  # Mêmes réglages que site/railway.toml : sans cette copie, chaque application remettrait les
  # valeurs par défaut que railway.toml corrige au déploiement suivant.
  build = { builder = "DOCKERFILE", dockerfile_path = "Dockerfile" }
  deploy = {
    healthcheck_path           = "/healthz"
    healthcheck_timeout        = 30
    restart_policy_type        = "ON_FAILURE"
    restart_policy_max_retries = 10
  }
}

resource "railway_custom_domain" "landing" {
  provider       = railwayc
  domain         = var.site_domain
  environment_id = railway_project.this.default_environment_id
  service_id     = railway_service.landing.railway_id
  target_port    = 8080
}

module "dns" {
  source  = "../../modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = var.zone
  records = {
    landing-route = {
      name = railway_custom_domain.landing.host_label == "" ? "@" : railway_custom_domain.landing.host_label
      type = "CNAME"
      data = railway_custom_domain.landing.dns_record_value
    }
    landing-verify = {
      name = railway_custom_domain.landing.verification_host_label == "" ? "_railway-verify" : railway_custom_domain.landing.verification_host_label
      type = "TXT"
      data = railway_custom_domain.landing.verification_record_value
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

# Migration from GoDaddy (Mastercard/restapi) to Cloudflare: the two records created through the
# GoDaddy v3 API are dropped from the state without any call to GoDaddy (no token needed). The
# GoDaddy zone stops being authoritative once the name servers point to Cloudflare.
removed {
  from = module.dns.restapi_object.record
  lifecycle {
    destroy = false
  }
}
