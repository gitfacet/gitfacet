output "dns_records" {
  description = "Records for modules/dns (empty when no DKIM key is given). Keys start with \"resend-\"."
  value       = { for k, r in local.records : k => r if local.dkim != "" }
}
