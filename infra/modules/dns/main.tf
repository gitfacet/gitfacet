# DNS records in a Cloudflare zone (cloudflare/cloudflare v5). The provider block lives in the
# calling root. CNAME flattening lets a CNAME sit on the zone apex ("@").
locals {
  records = {
    for k, r in var.records : k => {
      # The API returns fully qualified names: send them that way so that plans stay empty.
      name = r.name == "@" || r.name == var.zone ? var.zone : (
        endswith(r.name, ".${var.zone}") ? r.name : "${r.name}.${var.zone}"
      )
      type = r.type
      # TXT values are sent without surrounding quotes, whether or not the caller added them.
      content = r.type == "TXT" ? trimsuffix(trimprefix(r.data, "\""), "\"") : r.data
      # A proxied record always has an automatic TTL on Cloudflare.
      ttl     = r.proxied ? 1 : r.ttl
      proxied = r.proxied
      # Only MX records carry a priority (lower is preferred).
      priority = r.type == "MX" ? r.priority : null
    }
  }
}

resource "cloudflare_dns_record" "record" {
  for_each = local.records
  zone_id  = var.zone_id
  name     = each.value.name
  type     = each.value.type
  content  = each.value.content
  ttl      = each.value.ttl
  proxied  = each.value.proxied
  priority = each.value.priority
}
