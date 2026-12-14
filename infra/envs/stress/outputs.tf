output "project_id" {
  value = railway_project.this.id
}

output "gateway_url" {
  description = "Public address of the gateway (served only while active = true)."
  value       = local.public_url
}

output "oidc_issuer" {
  description = "Public issuer address of the ephemeral OIDC service."
  value       = local.oidc_issuer
}
