locals {
  has_environment = var.environment != null
  env_vars        = local.has_environment ? var.environment_variables : {}
  secret_names    = local.has_environment ? nonsensitive(toset(keys(var.environment_secrets))) : toset([])
}

resource "github_repository_environment" "this" {
  count               = local.has_environment ? 1 : 0
  repository          = var.repository
  environment         = var.environment
  prevent_self_review = false
  can_admins_bypass   = false

  dynamic "reviewers" {
    for_each = length(var.reviewer_user_ids) > 0 ? [1] : []
    content {
      users = var.reviewer_user_ids
    }
  }

  dynamic "deployment_branch_policy" {
    for_each = var.restrict_to_main ? [1] : []
    content {
      protected_branches     = false
      custom_branch_policies = true
    }
  }
}

resource "github_repository_environment_deployment_policy" "main" {
  count          = local.has_environment && var.restrict_to_main ? 1 : 0
  repository     = var.repository
  environment    = github_repository_environment.this[0].environment
  branch_pattern = "main"
}

resource "github_actions_environment_variable" "this" {
  for_each      = local.env_vars
  repository    = var.repository
  environment   = github_repository_environment.this[0].environment
  variable_name = each.key
  value         = each.value
}

resource "github_actions_environment_secret" "this" {
  for_each    = local.secret_names
  repository  = var.repository
  environment = github_repository_environment.this[0].environment
  secret_name = each.key
  value       = var.environment_secrets[each.key]
}

resource "github_repository_ruleset" "main" {
  count       = var.manage_main_ruleset ? 1 : 0
  name        = "main-protection"
  repository  = var.repository
  target      = "branch"
  enforcement = "active"

  conditions {
    ref_name {
      include = ["~DEFAULT_BRANCH"]
      exclude = []
    }
  }

  rules {
    deletion         = true
    non_fast_forward = true

    dynamic "pull_request" {
      for_each = var.require_pull_request ? [1] : []
      content {
        required_approving_review_count = 0
      }
    }
  }
}
