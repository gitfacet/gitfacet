locals {
  cli_redirect_uri = "http://127.0.0.1/callback"
}

resource "clerk_application_settings" "this" {
  count                = var.manage_instance_settings ? 1 : 0
  enable_organizations = true
}

# Public OAuth client for the gfct CLI. The provider sets neither redirect_uris nor
# pkce_required: terraform_data.gfct_pkce completes them via the Clerk API.
resource "clerk_oauth_application" "gfct" {
  name                   = "gfct-${var.env_name}"
  callback_url           = local.cli_redirect_uri
  scopes                 = "openid profile email offline_access"
  public                 = true
  consent_screen_enabled = false
  lifecycle {
    # Clerk reorders the scopes list.
    ignore_changes = [scopes]
  }
}

resource "terraform_data" "gfct_pkce" {
  triggers_replace = [clerk_oauth_application.gfct.id, local.cli_redirect_uri]
  provisioner "local-exec" {
    # CLERK_API_KEY is read from the tofu process environment: it appears neither in
    # configuration nor in state.
    command = "${path.module}/../../scripts/clerk-oauth-app-ensure.sh"
    environment = {
      OAUTH_APPLICATION_ID = clerk_oauth_application.gfct.id
      REDIRECT_URI         = local.cli_redirect_uri
    }
  }
}

resource "clerk_jwt_template" "git" {
  count    = var.jwt_template_name == null ? 0 : 1
  name     = var.jwt_template_name
  lifetime = 3600
  claims = jsonencode({
    aud            = var.gateway_public_url
    email          = "{{user.primary_email_address}}"
    email_verified = "{{user.email_verified}}"
    org_id         = "{{org.id}}"
  })
}

resource "clerk_organization" "e2e" {
  for_each = var.e2e_tenants
  # Organizations must be enabled on the instance first (same apply, on a new instance).
  depends_on = [clerk_application_settings.this]
  name       = each.value.organization
  slug       = each.value.organization
}

resource "clerk_user" "e2e" {
  for_each                  = var.e2e_tenants
  email_addresses           = [each.value.email]
  skip_password_requirement = true
}

resource "clerk_organization_membership" "e2e" {
  for_each        = var.e2e_tenants
  organization_id = clerk_organization.e2e[each.key].id
  user_id         = clerk_user.e2e[each.key].id
  role            = "org:admin"
}
