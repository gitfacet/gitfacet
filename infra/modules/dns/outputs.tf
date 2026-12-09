output "record_ids" {
  description = "recordId GoDaddy de chaque enregistrement, par clé."
  value       = { for k, r in restapi_object.record : k => r.id }
}
