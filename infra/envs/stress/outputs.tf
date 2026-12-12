output "project_id" {
  value = railway_project.this.id
}

output "gateway_url" {
  description = "Public address of the gateway (served only while active = true)."
  value       = local.public_url
}

output "oidc_issuer" {
  value = var.oidc_issuer
}

output "jwt_template" {
  description = "Clerk JWT template the load suite mints its Git tokens from."
  value       = "git-acl-stress"
}

output "user_ids" {
  description = "Clerk user id of each identity of the synthetic repository (not secret)."
  value       = { for k, u in clerk_user.load : k => u.id }
}
