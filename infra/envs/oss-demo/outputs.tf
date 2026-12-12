output "project_id" {
  value = railway_project.this.id
}

output "environment_id" {
  value = railway_project.this.default_environment_id
}

output "service_id" {
  value = railway_service.gateway.railway_id
}

output "gfct_client_id" {
  value = module.clerk.gfct_client_id
}

output "public_url" {
  value = "https://${var.demo_domain}"
}

output "dns_records" {
  value = module.dns.record_ids
}

output "deployed_image" {
  description = "Applied gateway image, read back by infra-ci for plans and manual applies."
  value       = railway_service.gateway.source.image.image
}
