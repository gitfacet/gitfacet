output "record_ids" {
  description = "Cloudflare identifier of each record, by key."
  value       = { for k, r in cloudflare_dns_record.record : k => r.id }
}
