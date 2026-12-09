variable "repository" {
  description = "Nom du dépôt (sans propriétaire ; le propriétaire est fixé par le fournisseur)."
  type        = string
}

variable "environment" {
  description = "Environnement GitHub Actions à gérer ; null = aucun (règle sur main seule)."
  type        = string
  default     = null
}

variable "reviewer_user_ids" {
  description = "Identifiants numériques des personnes qui valident un déploiement (6 au plus)."
  type        = list(number)
  default     = []
  validation {
    condition     = length(var.reviewer_user_ids) <= 6
    error_message = "GitHub accepte 6 relecteurs au plus par environnement."
  }
}

variable "environment_variables" {
  description = "Variables d'environnement GitHub Actions (non secrètes)."
  type        = map(string)
  default     = {}
}

variable "environment_secrets" {
  description = "Secrets d'environnement GitHub Actions."
  type        = map(string)
  default     = {}
  sensitive   = true
}

variable "manage_main_ruleset" {
  description = "Pose la règle sur main : suppression et réécriture d'historique interdites."
  type        = bool
  default     = false
}

variable "require_pull_request" {
  description = "Exige une demande de fusion sur main (à n'activer qu'après avoir donné un droit de contournement au robot cd-dist)."
  type        = bool
  default     = false
}
