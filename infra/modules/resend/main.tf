# DNS records Resend needs to send from var.domain, in the shape of modules/dns `records`.
# No provider and no API call: Resend generates the DKIM key when the domain is added (dashboard or
# API) and the caller passes it in. Records, relative to the zone (Resend, Domains > <domain>):
#   resend._domainkey.<domain>  TXT    DKIM public key (signs the From: domain)        -> dns_records
#   send.<domain>               CNAME  send.forge.rmta.net (Return-Path, SPF)           -> return_path_records
#   rsend.<domain>              CNAME  rsend-<region code>.forge.rmta.net (SPF, region) -> return_path_records
# The two CNAMEs are a separate output so that the caller can apply them in a second modules/dns
# instance that depends on the first one: a CNAME must be alone on its name, and Cloudflare refuses
# to create it while an older record (the former MX and TXT on `send`) still exists there.
# DMARC (tells mailbox providers what to do with mail that claims this domain without coming from it)
# is published with the DKIM record, in dns_records, as an observe-only policy (p=none):
#   _dmarc.<domain>             TXT    v=DMARC1; p=none;                                -> dns_records
# A second _dmarc record on the same name invalidates both: keep this the only one on the domain.
locals {
  domain = lower(trimsuffix(trimspace(var.domain), "."))
  zone   = lower(trimsuffix(trimspace(var.zone), "."))
  # Label of the domain relative to the zone: "" for the apex.
  label = local.domain == local.zone ? "" : trimsuffix(local.domain, ".${local.zone}")
  under = local.label == "" ? "" : ".${local.label}"
  dkim  = trimspace(var.dkim_public_key)
  # Region code in the rsend target, as Resend shows it. Only the regions whose target was read in
  # Resend are listed (variables.tf refuses the others).
  region_code = { "eu-west-1" = "euw1" }[var.region]
  # Same attributes on every record, so each map has a single object type. DNS only (not proxied).
  dkim_records = {
    resend-dkim  = { name = "resend._domainkey${local.under}", type = "TXT", data = local.dkim, priority = null }
    resend-dmarc = { name = "_dmarc${local.under}", type = "TXT", data = "v=DMARC1; p=none;", priority = null }
  }
  return_path_records = {
    resend-send  = { name = "send${local.under}", type = "CNAME", data = "send.forge.rmta.net", priority = null }
    resend-rsend = { name = "rsend${local.under}", type = "CNAME", data = "rsend-${local.region_code}.forge.rmta.net", priority = null }
  }
}

check "domain_in_zone" {
  assert {
    condition     = local.domain == local.zone || endswith(local.domain, ".${local.zone}")
    error_message = "The Resend domain ${local.domain} is not inside the zone ${local.zone}."
  }
}
