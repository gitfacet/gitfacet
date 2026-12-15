#!/usr/bin/env bash
# assert-auth-config.sh <staging|production>
# Fails unless the sign-in settings a cd-saas job is about to apply are present and well formed.
# Sign-in runs in the web app (Better Auth); its secrets go to the Railway web service.
#
# A job that declares a GitHub environment silently falls back to the repository-level secret or
# variable when the environment has none: set every value below in each GitHub environment
# ("staging", "production"), never at repository level, so the two never share a secret.
#
# Reads (environment variables, as the workflow passes them):
#   BETTER_AUTH_SECRET    at least 32 characters (openssl rand -base64 32); only its length is read.
#   RESEND_API_KEY or BETTER_AUTH_API_KEY  at least one: sign-in codes and invitations go through
#                         Resend's SMTP relay (preferred) or Better Auth Infrastructure; with neither,
#                         nobody can verify an email.
#   RESEND_DKIM_PUBLIC_KEY  with RESEND_API_KEY: the DKIM TXT value Resend shows for the domain
#                         ("p=..."), so the sending domain's DNS records exist and Resend accepts mail.
#   GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET  both or neither ("Continue with Google").
#   production only: GH_APP_ID, GH_APP_SLUG, GH_APP_PRIVATE_KEY, GH_APP_WEBHOOK_SECRET,
#   GH_APP_CLIENT_ID, GH_APP_CLIENT_SECRET.
#   AUTH_GITHUB_ENVIRONMENT  GitHub environment named in the failure message (default: the env).
# Never prints a secret value. Exit 0 when complete, 1 otherwise (every problem listed), 64 on
# bad usage.
{ set +x; } 2>/dev/null
set -euo pipefail

env_name=${1:-}
case "$env_name" in
  staging | production) ;;
  *) echo "usage: $0 <staging|production>" >&2; exit 64 ;;
esac
gh_env=${AUTH_GITHUB_ENVIRONMENT:-$env_name}

problems=()
secret=${BETTER_AUTH_SECRET:-}
if [[ -z $secret ]]; then
  problems+=("BETTER_AUTH_SECRET is not set")
elif ((${#secret} < 32)); then
  problems+=("BETTER_AUTH_SECRET is shorter than 32 characters (use: openssl rand -base64 32)")
fi
if [[ -z ${RESEND_API_KEY:-} && -z ${BETTER_AUTH_API_KEY:-} ]]; then
  problems+=("neither RESEND_API_KEY (Resend, API keys) nor BETTER_AUTH_API_KEY (Better Auth dashboard) is set: no email can be sent")
fi
if [[ -n ${RESEND_API_KEY:-} ]]; then
  dkim=${RESEND_DKIM_PUBLIC_KEY:-}
  if [[ -z $dkim ]]; then
    problems+=("RESEND_DKIM_PUBLIC_KEY is not set (Resend, Domains, the TXT value of resend._domainkey)")
  elif [[ $dkim != p=* ]]; then
    problems+=("RESEND_DKIM_PUBLIC_KEY must be the TXT value of resend._domainkey, starting with \"p=\"")
  fi
fi
if [[ -n ${GOOGLE_CLIENT_ID:-} && -z ${GOOGLE_CLIENT_SECRET:-} ]] || [[ -z ${GOOGLE_CLIENT_ID:-} && -n ${GOOGLE_CLIENT_SECRET:-} ]]; then
  problems+=("GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET must be set together")
fi
if [[ $env_name == production ]]; then
  for v in GH_APP_ID GH_APP_SLUG GH_APP_PRIVATE_KEY GH_APP_WEBHOOK_SECRET GH_APP_CLIENT_ID GH_APP_CLIENT_SECRET; do
    [[ -n ${!v:-} ]] || problems+=("$v is not set")
  done
fi

if ((${#problems[@]})); then
  for p in "${problems[@]}"; do
    echo "::error title=Sign-in settings (${gh_env})::$p in the GitHub environment \"${gh_env}\"."
  done
  exit 1
fi
echo "Sign-in settings of ${gh_env} are complete."
