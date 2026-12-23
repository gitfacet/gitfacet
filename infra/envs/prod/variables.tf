variable "railway_token" {
  description = "Railway workspace token (secret RAILWAY_API_TOKEN)."
  type        = string
  sensitive   = true
}

variable "cloudflare_api_token" {
  description = "Cloudflare API token scoped to the zone (secret CLOUDFLARE_API_TOKEN)."
  type        = string
  sensitive   = true
}

variable "cloudflare_api_url" {
  description = "Base URL of the Cloudflare v4 API."
  type        = string
  default     = "https://api.cloudflare.com/client/v4"
}

variable "cloudflare_zone_id" {
  description = "Cloudflare zone identifier of gitfacet.com (repository variable CLOUDFLARE_ZONE_ID)."
  type        = string
}

variable "workspace_id" {
  description = "Railway workspace ID ('Git Facet')."
  type        = string
  default     = "0bd3c23c-5f19-401e-9671-801c378e8e30"
}

variable "zone" {
  description = "DNS zone."
  type        = string
  default     = "gitfacet.com"
}

variable "github_owner" {
  description = "GitHub repository owner."
  type        = string
  default     = "gitfacet"
}

variable "github_repository" {
  description = "GitHub repository whose environments and rulesets are managed."
  type        = string
  default     = "gitfacet"
}

variable "manage_github" {
  description = "false while INFRA_GITHUB_TOKEN is unset: skips calling the github module."
  type        = bool
  default     = true
}

variable "web_domain" {
  description = "Canonical public domain for the unified Next.js web application (web/)."
  type        = string
  default     = "gitfacet.com"
}

variable "gateway_domain" {
  description = "Gateway domain."
  type        = string
  default     = "git.gitfacet.com"
}

variable "reviewer_user_ids" {
  description = "Numeric GitHub user IDs of production deployment reviewers."
  type        = list(number)
  default     = []
}

variable "otel_exporter_otlp_endpoint" {
  description = "Optional Grafana Cloud OTLP/HTTP endpoint for the SaaS gateway (GitHub environment variable). Empty disables export."
  type        = string
  default     = ""
  nullable    = false
}

variable "otel_exporter_otlp_headers" {
  description = "Optional Grafana Cloud OTLP authorization header (GitHub environment secret)."
  type        = string
  sensitive   = true
  default     = ""
  nullable    = false
}

variable "otel_traces_sampler_arg" {
  description = "Fraction of SaaS gateway traces to export."
  type        = string
  default     = "0.25"
  nullable    = false
}

variable "otel_exporter_otlp_compression" {
  description = "Compression for SaaS gateway OTLP exports."
  type        = string
  default     = "gzip"
  nullable    = false
}

variable "gateway_image" {
  description = "SaaS gateway image (digest-pinned reference)."
  type        = string
}

variable "web_image" {
  description = "Web app image, built from web/Dockerfile (digest-pinned reference)."
  type        = string
}

variable "ghcr_pull_username" {
  description = "GitHub account owning the pull token (variable GHCR_PULL_USERNAME)."
  type        = string
}

variable "ghcr_pull_token" {
  description = "Classic read:packages token (secret GHCR_PULL_TOKEN)."
  type        = string
  sensitive   = true
}

variable "better_auth_secret" {
  description = "Better Auth secret of the web app (secret BETTER_AUTH_SECRET, 32+ random bytes). It signs sessions and encrypts the issuer's signing keys: rotating it signs everyone out."
  type        = string
  sensitive   = true
}

variable "better_auth_api_key" {
  description = "Better Auth Infrastructure API key (secret BETTER_AUTH_API_KEY): dashboard and audit logs, and transactional email when Resend is not configured. Empty: not sent to Railway."
  type        = string
  sensitive   = true
  default     = ""
  nullable    = false
}

variable "resend_api_key" {
  description = "Resend API key with sending access (secret RESEND_API_KEY), given to the web app as SMTP_PASSWORD for the smtp.resend.com relay. Empty: SMTP off, email goes through Better Auth Infrastructure. Changing it needs a secrets_version bump."
  type        = string
  sensitive   = true
  default     = ""
  nullable    = false
}

variable "resend_dkim_public_key" {
  description = "DKIM public key Resend shows for the web domain (variable RESEND_DKIM_PUBLIC_KEY, the \"p=...\" TXT value of resend._domainkey). Empty: no Resend DNS record."
  type        = string
  default     = ""
  nullable    = false
}

variable "resend_region" {
  description = "Resend region chosen when adding the domain (variable RESEND_REGION, optional): gitfacet.com is in eu-west-1."
  type        = string
  default     = "eu-west-1"
  nullable    = false
}

variable "email_from" {
  description = "Sender of transactional email (EMAIL_FROM). Null: \"GitFacet <no-reply@<web_domain>>\"."
  type        = string
  default     = null
}

variable "google_client_id" {
  description = "Google OAuth client ID for \"Continue with Google\" (variable GOOGLE_CLIENT_ID). Empty (or without the secret) hides the button and offers email sign-in only."
  type        = string
  default     = ""
}

variable "google_client_secret" {
  description = "Google OAuth client secret (secret GOOGLE_CLIENT_SECRET)."
  type        = string
  sensitive   = true
  default     = ""
}

variable "github_oauth_client_id" {
  description = "GitHub OAuth App client ID for \"Continue with GitHub\" (GitHub variable GH_OAUTH_CLIENT_ID). Empty (or without the secret) hides the button."
  type        = string
  default     = ""
}

variable "github_oauth_client_secret" {
  description = "GitHub OAuth App client secret (GitHub secret GH_OAUTH_CLIENT_SECRET), separate from the GitHub App credentials."
  type        = string
  sensitive   = true
  default     = ""
}


variable "github_storage_mode" {
  description = "Managed GitHub Storage mode (variable GH_STORAGE_MODE). Empty disables storage integration."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_storage_app_id" {
  description = "Managed GitHub Storage App ID (secret GH_STORAGE_APP_ID)."
  type        = string
  sensitive   = true
  default     = ""
  nullable    = false
}

variable "github_storage_app_private_key" {
  description = "Managed GitHub Storage App private key (secret GH_STORAGE_APP_PRIVATE_KEY)."
  type        = string
  sensitive   = true
  default     = ""
  nullable    = false
}

variable "github_storage_org" {
  description = "Managed GitHub Storage organization (variable GH_STORAGE_ORG)."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_storage_installation_id" {
  description = "Managed GitHub Storage App installation ID (variable GH_STORAGE_INSTALLATION_ID)."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_storage_pool" {
  description = "Managed GitHub Storage repository pool (variable GH_STORAGE_POOL)."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_storage_mutation_concurrency" {
  description = "Managed GitHub Storage mutation concurrency (variable GH_STORAGE_MUTATION_CONCURRENCY)."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_storage_mutation_min_interval_ms" {
  description = "Managed GitHub Storage minimum mutation interval in milliseconds (variable GH_STORAGE_MUTATION_MIN_INTERVAL_MS)."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_storage_max_retries" {
  description = "Managed GitHub Storage maximum retries (variable GH_STORAGE_MAX_RETRIES)."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_ci_app" {
  description = "Dedicated GitHub CI App. Omit to keep BYO runners disabled."
  type = object({
    id            = string
    slug          = string
    private_key   = string
    client_id     = string
    client_secret = string
  })
  sensitive = true
  default   = null
}

variable "github_ci_oidc_audience" {
  description = "Optional OIDC audience for GitHub Actions runners."
  type        = string
  default     = ""
  nullable    = false
}

variable "ci_job_oidc_private_key" {
  description = "PEM key (P-256 or RSA) that signs the identity tokens of CI jobs. Omit to keep managed CI and external runner pools disabled."
  type        = string
  default     = ""
  nullable    = false
  sensitive   = true
}

variable "fly_api_token" {
  description = "Fly.io organization token for managed CI. Managed CI stays off unless the token, organization, image and job identity key are all set."
  type        = string
  default     = ""
  nullable    = false
  sensitive   = true
}

variable "fly_ci_org" {
  description = "Fly.io organization of the managed CI machines."
  type        = string
  default     = ""
  nullable    = false
}

variable "fly_ci_runner_image" {
  description = "CI runner image with a version tag or a SHA-256 digest."
  type        = string
  default     = ""
  nullable    = false
}

variable "fly_ci_region" {
  description = "Optional three-letter Fly.io region."
  type        = string
  default     = ""
  nullable    = false
}

variable "fly_ci_oidc_audience" {
  description = "Optional audience of the Fly.io machine identity."
  type        = string
  default     = ""
  nullable    = false
}

variable "github_app" {
  description = "Environment GitHub App values written by infra/github-app/create-app.sh."
  type = object({
    id             = string
    slug           = string
    private_key    = string
    webhook_secret = string
    client_id      = string
    client_secret  = string
  })
  sensitive = true
}

variable "secrets_version" {
  description = "Bump to re-send secret variables to Railway."
  type        = string
  default     = "6"
}

variable "web_cdn_enabled" {
  description = "Railway CDN (edge cache) in front of the web service (build assets only). false switches it off (change the default here, or TF_VAR_web_cdn_enabled=false)."
  type        = bool
  default     = true
  nullable    = false
}

variable "slack_bot_token" {
  description = "Slack bot token (secret SLACK_BOT_TOKEN, xoxb-..., scope chat:write) that posts \"request access\" submissions to the form-submissions channel. Empty: the form answers with an error."
  type        = string
  sensitive   = true
  default     = ""
}

variable "gitfacet_admin_org_id" {
  description = "Organization id (org_...) of GitFacet's own workspace (variable GITFACET_ADMIN_ORG_ID). Its owners and admins are the GitFacet admins: they reach /admin and enroll clients during the invite-only beta. An id, not a slug: slugs can be renamed and reused. Empty: nobody is a GitFacet admin."
  type        = string
  default     = ""
}
