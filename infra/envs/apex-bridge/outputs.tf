output "public_url" {
  value = "https://${var.apex_domain}"
}

output "apex_target" {
  description = "Current target of the apex CNAME."
  value       = var.apex_target
}

output "pages_subdomain" {
  description = "Default *.pages.dev address of the former Pages project: apex target for a rollback."
  value       = cloudflare_pages_project.landing.subdomain
}

output "dns_records" {
  description = "Cloudflare identifier of each record, by key (needed by prod to import them)."
  value       = module.dns.record_ids
}

output "redirect_ruleset_id" {
  description = "Identifier of the www redirect ruleset (needed by prod to import it)."
  value       = module.edge.ruleset_id
}
