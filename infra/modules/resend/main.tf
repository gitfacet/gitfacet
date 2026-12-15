# DNS records Resend needs to send from var.domain, in the shape of modules/dns `records`.
# No provider and no API call: Resend generates the DKIM key when the domain is added (dashboard or
# API) and the caller passes it in. Records, relative to the zone:
#   resend._domainkey.<domain>  TXT  DKIM public key (signs the From: domain)
#   send.<domain>               MX   feedback-smtp.<region>.amazonses.com, bounces (Return-Path)
#   send.<domain>               TXT  SPF for the Return-Path domain
# No DMARC record here: a second _dmarc record on the same name invalidates both, so DMARC stays
# with whoever owns the domain's mail policy.
locals {
  domain = lower(trimsuffix(trimspace(var.domain), "."))
  zone   = lower(trimsuffix(trimspace(var.zone), "."))
  # Label of the domain relative to the zone: "" for the apex.
  label = local.domain == local.zone ? "" : trimsuffix(local.domain, ".${local.zone}")
  under = local.label == "" ? "" : ".${local.label}"
  dkim  = trimspace(var.dkim_public_key)
  # Same attributes on every record, so the map has a single object type.
  records = {
    resend-dkim = { name = "resend._domainkey${local.under}", type = "TXT", data = local.dkim, priority = null }
    resend-mx   = { name = "send${local.under}", type = "MX", data = "feedback-smtp.${var.region}.amazonses.com", priority = 10 }
    resend-spf  = { name = "send${local.under}", type = "TXT", data = "v=spf1 include:amazonses.com ~all", priority = null }
  }
}

check "domain_in_zone" {
  assert {
    condition     = local.domain == local.zone || endswith(local.domain, ".${local.zone}")
    error_message = "The Resend domain ${local.domain} is not inside the zone ${local.zone}."
  }
}
