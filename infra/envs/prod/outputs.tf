output "project_id" {
  value = railway_project.saas_prod.id
}

output "environment_id" {
  value = railway_project.saas_prod.default_environment_id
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

output "web_domain" {
  description = "Railway custom domain of the web service (CNAME target, _railway-verify name and value), published on the apex by envs/apex-bridge."
  value       = module.railway.web_domain
}

output "variable_names" {
  description = "Names of the variables each Railway service receives (no values)."
  value       = module.railway.variable_names
}
