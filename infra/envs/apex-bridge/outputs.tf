output "public_url" {
  value = "https://${var.apex_domain}"
}

output "apex_mode" {
  description = "Position of the apex applied by the last run: pages or railway (read by cd-saas.yml verify-production)."
  value       = var.apex_mode
}

output "apex_target" {
  description = "Current target of the apex CNAME."
  value       = local.apex_target

  # Fails the plan, before any change, when the apex is asked to point at a production that does
  # not exist yet, could not be read, or has no CNAME target.
  precondition {
    condition     = var.apex_mode == "pages" || local.railway_target != ""
    error_message = "apex_mode = railway needs the web_domain output of infra/envs/prod with a CNAME target (apply production first; apex-position.sh says why production was not read). Nothing was changed: use apex_mode = pages."
  }
}

output "railway_target" {
  description = "CNAME target of the production web custom domain, read from the production state (null when production is not read)."
  value       = local.railway_target == "" ? null : local.railway_target
}

output "pages_subdomain" {
  description = "Default *.pages.dev address of the former Pages project: apex target when apex_mode = pages."
  value       = cloudflare_pages_project.landing.subdomain
}

output "dns_records" {
  description = "Cloudflare identifier of each record managed by this root, by key."
  value       = module.dns.record_ids
}

output "redirect_ruleset_id" {
  description = "Identifier of the www redirect ruleset managed by this root."
  value       = module.edge.ruleset_id
}
