output "environment" {
  description = "Nom de l'environnement GitHub géré, ou null."
  value       = local.has_environment ? github_repository_environment.this[0].environment : null
}

output "ruleset_id" {
  description = "Identifiant de la règle sur main, ou null."
  value       = var.manage_main_ruleset ? github_repository_ruleset.main[0].ruleset_id : null
}
