output "pages_project_name" {
  description = "Cloudflare Pages project of the landing page (target of wrangler pages deploy)."
  value       = cloudflare_pages_project.landing.name
}

output "pages_subdomain" {
  description = "Default *.pages.dev address of the project, target of the apex CNAME."
  value       = cloudflare_pages_project.landing.subdomain
}

output "public_url" {
  value = "https://${var.site_domain}"
}

output "dns_records" {
  value = module.dns.record_ids
}

output "redirect_ruleset_id" {
  value = module.edge.ruleset_id
}
