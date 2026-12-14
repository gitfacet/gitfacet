output "project_id" {
  value = railway_project.saas.id
}

output "environment_id" {
  value = railway_project.saas.default_environment_id
}

output "deployed_images" {
  value = module.railway.deployed_images
}

output "service_ids" {
  value = module.railway.service_ids
}

output "oidc_issuer" {
  value = local.oidc_issuer
}

output "gfct_client_id" {
  value = local.gfct_client_id
}

output "dns_records" {
  value = module.dns.record_ids
}

output "variable_names" {
  description = "Names of the variables each Railway service receives (no values)."
  value       = module.railway.variable_names
}
