output "dns_records" {
  description = "DKIM record for modules/dns (empty when no DKIM key is given). Key \"resend-dkim\"."
  value       = local.dkim == "" ? {} : local.dkim_records
}

output "return_path_records" {
  description = <<-EOT
    CNAME records send and rsend for a second modules/dns instance that depends on the one holding
    dns_records (empty when no DKIM key is given). Keys start with "resend-".
  EOT
  value       = local.dkim == "" ? {} : local.return_path_records
}
