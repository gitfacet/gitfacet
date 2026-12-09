locals {
  domains = { web = railway_custom_domain.web, gateway = railway_custom_domain.gateway }
}

output "dns_records" {
  description = "Enregistrements prêts pour le module dns : un CNAME (routage) et un TXT (preuve de propriété) par domaine."
  value = merge(
    { for k, d in local.domains : "${k}-route" => {
      name = d.host_label == "" ? "@" : d.host_label
      type = "CNAME"
      data = d.dns_record_value
      ttl  = 600
    } },
    { for k, d in local.domains : "${k}-verify" => {
      name = d.verification_host_label
      type = "TXT"
      data = d.verification_record_value
      ttl  = 600
    } },
  )
}

output "service_ids" {
  description = "Identifiants Railway des services."
  value       = { web = railway_service.web.railway_id, gateway = railway_service.gateway.railway_id }
}

output "deployed_images" {
  description = "Images appliquées, relues par cd-saas pour le retour arrière."
  value       = { gateway = var.gateway_image, web = var.web_image }
}

output "internal_api_secret" {
  description = "Secret partagé entre la passerelle et le site."
  value       = random_password.internal_api_secret.result
  sensitive   = true
}
