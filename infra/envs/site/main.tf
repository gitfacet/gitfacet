# Landing statique Astro (site/) : projet gitfacet-site, service landing alimenté par `railway up`
# (cd-site.yml), domaine www.gitfacet.com et son DNS. La redirection gitfacet.com -> www se règle
# dans l'interface GoDaddy (le jeton n'a pas le droit domains.forward:update).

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
  source    = "../../modules/dns"
  providers = { restapi.godaddy = restapi.godaddy }
  zone      = var.zone
  records = {
    landing-route = {
      name = railway_custom_domain.landing.host_label == "" ? "@" : railway_custom_domain.landing.host_label
      type = "CNAME"
      data = railway_custom_domain.landing.dns_record_value
    }
    landing-verify = {
      name = railway_custom_domain.landing.verification_host_label
      type = "TXT"
      data = railway_custom_domain.landing.verification_record_value
    }
  }
}
