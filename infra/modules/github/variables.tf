variable "repository" {
  description = "Repository name (without owner; owner is fixed by the provider)."
  type        = string
}

variable "environment" {
  description = "GitHub Actions environment to manage; null = none (main branch ruleset only)."
  type        = string
  default     = null
}

variable "reviewer_user_ids" {
  description = "Numeric GitHub user IDs of deployment reviewers (at most 6)."
  type        = list(number)
  default     = []
  validation {
    condition     = length(var.reviewer_user_ids) <= 6
    error_message = "GitHub allows at most 6 reviewers per environment."
  }
}

variable "environment_variables" {
  description = "GitHub Actions environment variables (non-secret)."
  type        = map(string)
  default     = {}
}

variable "environment_secrets" {
  description = "GitHub Actions environment secrets."
  type        = map(string)
  default     = {}
  sensitive   = true
}

variable "restrict_to_main" {
  description = "Restrict deployments to the main branch via a custom deployment branch policy."
  type        = bool
  default     = false
}

variable "manage_main_ruleset" {
  description = "Create the main branch ruleset: forbid branch deletion and history rewrites."
  type        = bool
  default     = false
}

variable "require_pull_request" {
  description = "Require a pull request on main (enable only after granting bypass permission to the cd-dist bot)."
  type        = bool
  default     = false
}
