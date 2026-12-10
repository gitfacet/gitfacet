output "environment" {
  description = "Name of the managed GitHub environment, or null."
  value       = local.has_environment ? github_repository_environment.this[0].environment : null
}

output "ruleset_id" {
  description = "ID of the main branch ruleset, or null."
  value       = var.manage_main_ruleset ? github_repository_ruleset.main[0].ruleset_id : null
}
