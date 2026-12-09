output "gfct_client_id" {
  description = "Identifiant du client OAuth public de la CLI."
  value       = clerk_oauth_application.gfct.client_id
}

output "oidc_discovery_url" {
  description = "Adresse de découverte OpenID de l'instance."
  value       = clerk_oauth_application.gfct.discovery_url
}

output "e2e_org_ids" {
  description = "Identifiants Clerk des organisations de test, par locataire."
  value       = { for k, o in clerk_organization.e2e : k => o.id }
}

output "e2e_user_ids" {
  description = "Identifiants Clerk des comptes de test, par locataire."
  value       = { for k, u in clerk_user.e2e : k => u.id }
}
