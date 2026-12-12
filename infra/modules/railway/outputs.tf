locals {
  custom  = var.domain_mode == "custom"
  domains = local.custom ? { web = railway_custom_domain.web, gateway = railway_custom_domain.gateway } : {}
}

output "dns_records" {
  description = "Records ready for the dns module: one CNAME (routing) and one TXT (ownership proof) per domain, DNS only with an automatic TTL. Empty when domain_mode = railway."
  value = merge(
    { for k, d in local.domains : "${k}-route" => {
      name = d.host_label == "" ? "@" : d.host_label
      type = "CNAME"
      data = d.dns_record_value
    } },
    { for k, d in local.domains : "${k}-verify" => {
      name = d.verification_host_label
      type = "TXT"
      data = d.verification_record_value
    } },
  )
}

output "web_domain" {
  description = "Railway custom domain of the web service on its own: the CNAME target and the ownership TXT record that the public DNS must publish (read by envs/apex-bridge through the prod outputs). null when domain_mode = railway."
  value = local.custom ? {
    domain             = railway_custom_domain.web.domain
    cname_target       = railway_custom_domain.web.dns_record_value
    verification_name  = railway_custom_domain.web.verification_host_label
    verification_value = railway_custom_domain.web.verification_record_value
  } : null
}

output "public_urls" {
  description = "Public https addresses of the web app and the gateway."
  value = local.custom ? {
    web     = "https://${var.web_domain}"
    gateway = "https://${var.gateway_domain}"
    } : {
    web     = "https://${railway_service_domain.web.domain}"
    gateway = "https://${railway_service_domain.gateway.domain}"
  }
}

output "service_ids" {
  description = "Railway service IDs."
  value       = { web = railway_service.web.railway_id, gateway = railway_service.gateway.railway_id }
}

output "deployed_images" {
  # Read from the services, not from the input variables: a targeted apply that does not touch
  # the services (cd-saas.yml creates the Clerk DNS records first) must not record images that
  # were never deployed, or a re-run would take them for the previous version.
  description = "Applied images, read back by cd-saas for rollbacks."
  value       = { gateway = railway_service.gateway.source.image.image, web = railway_service.web.source.image.image }
}

output "internal_api_secret" {
  description = "Shared secret between the gateway and web app."
  value       = random_password.internal_api_secret.result
  sensitive   = true
}

output "variable_names" {
  description = "Names (never values) of the variables each service receives, for infra/tests/service-env.py."
  value = {
    web     = sort(concat(keys(local.web_variables), nonsensitive(keys(local.web_secret_variables)), keys(local.web_variable_references)))
    gateway = sort(concat(keys(local.gateway_variables), nonsensitive(keys(local.gateway_secret_variables))))
  }
}
