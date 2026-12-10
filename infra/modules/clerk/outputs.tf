output "gfct_client_id" {
  description = "Client ID of the public CLI OAuth application."
  value       = clerk_oauth_application.gfct.client_id
}

output "oidc_discovery_url" {
  description = "OpenID Connect discovery URL of the instance."
  value       = clerk_oauth_application.gfct.discovery_url
}

output "e2e_org_ids" {
  description = "Clerk IDs of the test organizations, keyed by tenant."
  value       = { for k, o in clerk_organization.e2e : k => o.id }
}

output "e2e_user_ids" {
  description = "Clerk IDs of the test user accounts, keyed by tenant."
  value       = { for k, u in clerk_user.e2e : k => u.id }
}
