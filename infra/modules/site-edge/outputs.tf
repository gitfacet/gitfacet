output "ruleset_id" {
  description = "Identifier of the redirect ruleset (zone entrypoint of http_request_dynamic_redirect)."
  value       = cloudflare_ruleset.www_redirect.id
}

output "settings" {
  description = "Zone settings applied, by setting identifier."
  value       = { for k, s in cloudflare_zone_setting.this : k => s.value }
}
