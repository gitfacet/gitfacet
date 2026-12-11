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

output "gfct_client_id" {
  value = module.clerk.gfct_client_id
}

output "e2e_org_ids" {
  value = module.clerk.e2e_org_ids
}

output "e2e_user_ids" {
  value = module.clerk.e2e_user_ids
}

output "dns_records" {
  value = merge(module.dns.record_ids, module.dns_clerk.record_ids)
}

output "variable_names" {
  description = "Names of the variables each Railway service receives (no values)."
  value       = module.railway.variable_names
}
