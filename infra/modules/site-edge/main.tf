# Cloudflare edge of the unified public web domain: zone-wide TLS settings and the 301 redirect from
# www.<canonical_host> to https://<canonical_host>, path and query string kept. The www name
# itself is a proxied placeholder record (AAAA 100::) declared with the other DNS records:
# without it, no request for www reaches the redirect rule.

locals {
  zone_settings = {
    ssl              = var.settings.ssl
    always_use_https = var.settings.always_use_https
    min_tls_version  = var.settings.min_tls_version
  }
}

resource "cloudflare_zone_setting" "this" {
  for_each   = local.zone_settings
  zone_id    = var.zone_id
  setting_id = each.key
  value      = each.value
}

# Single zone entrypoint of the http_request_dynamic_redirect phase (Single Redirects).
resource "cloudflare_ruleset" "www_redirect" {
  zone_id     = var.zone_id
  name        = "Redirect www to apex"
  description = "Redirects www.${var.canonical_host} to https://${var.canonical_host}."
  kind        = "zone"
  phase       = "http_request_dynamic_redirect"
  rules = [{
    ref         = "www_to_apex"
    description = "www.${var.canonical_host} -> https://${var.canonical_host}"
    expression  = "(http.host eq \"www.${var.canonical_host}\")"
    action      = "redirect"
    enabled     = true
    action_parameters = {
      from_value = {
        status_code           = var.redirect_status_code
        preserve_query_string = true
        target_url = {
          expression = "concat(\"https://${var.canonical_host}\", http.request.uri.path)"
        }
      }
    }
  }]
}
