output "project_id" {
  value = railway_project.this.id
}

output "environment_id" {
  value = railway_project.this.default_environment_id
}

output "service_id" {
  value = railway_service.landing.railway_id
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
