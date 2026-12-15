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
#   BETTER_AUTH_API_KEY   Better Auth Infrastructure key: sign-in codes and invitations are sent
#                         through it; without it nobody can verify an email.
#   GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET  both or neither ("Continue with Google").
#   production only: GH_APP_ID, GH_APP_SLUG, GH_APP_PRIVATE_KEY, GH_APP_WEBHOOK_SECRET,
#   GH_APP_CLIENT_ID, GH_APP_CLIENT_SECRET.
#   AUTH_GITHUB_ENVIRONMENT  GitHub environment named in the failure message (default: the env).
#   AUTH_CHECK_LIVE=1     also ask Better Auth Infrastructure whether BETTER_AUTH_API_KEY is
#                         accepted (read-only: lists the email templates, sends nothing). A key it
#                         rejects (HTTP 401/403) fails the check: the web app would answer
#                         "code sent" while every email is refused. Any other answer, or no answer,
#                         is only a warning, so an outage at Better Auth does not block a deploy.
#   BETTER_AUTH_API_URL   Better Auth Infrastructure base URL (default https://dash.better-auth.com).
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
[[ -n ${BETTER_AUTH_API_KEY:-} ]] || problems+=("BETTER_AUTH_API_KEY is not set (Better Auth dashboard, API keys)")
if [[ -n ${GOOGLE_CLIENT_ID:-} && -z ${GOOGLE_CLIENT_SECRET:-} ]] || [[ -z ${GOOGLE_CLIENT_ID:-} && -n ${GOOGLE_CLIENT_SECRET:-} ]]; then
  problems+=("GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET must be set together")
fi
if [[ $env_name == production ]]; then
  for v in GH_APP_ID GH_APP_SLUG GH_APP_PRIVATE_KEY GH_APP_WEBHOOK_SECRET GH_APP_CLIENT_ID GH_APP_CLIENT_SECRET; do
    [[ -n ${!v:-} ]] || problems+=("$v is not set")
  done
fi

# Live key check (cd-saas deploy jobs). The key travels in a header read from stdin, never in argv.
if [[ ${AUTH_CHECK_LIVE:-0} == 1 && -n ${BETTER_AUTH_API_KEY:-} ]]; then
  api=${BETTER_AUTH_API_URL:-https://dash.better-auth.com}
  api=${api%/}
  [[ $api == */api ]] || api=$api/api
  code=$(printf 'Authorization: Bearer %s\n' "$BETTER_AUTH_API_KEY" |
    curl -sS -o /dev/null -w '%{http_code}' --max-time 15 -H @- "$api/v1/email/templates" 2>/dev/null) || code=000
  case "$code" in
    2??) echo "Better Auth Infrastructure accepts BETTER_AUTH_API_KEY of ${gh_env}." ;;
    401 | 403)
      problems+=("BETTER_AUTH_API_KEY is rejected by Better Auth Infrastructure (HTTP $code): no sign-in code, verification code or invitation can be sent. Create a new key in the Better Auth dashboard (dash.better-auth.com, API keys) and replace the secret")
      ;;
    *) echo "::warning title=Sign-in settings (${gh_env})::Could not confirm BETTER_AUTH_API_KEY with Better Auth Infrastructure (HTTP $code)." ;;
  esac
fi

if ((${#problems[@]})); then
  for p in "${problems[@]}"; do
    echo "::error title=Sign-in settings (${gh_env})::$p in the GitHub environment \"${gh_env}\"."
  done
  exit 1
fi
echo "Sign-in settings of ${gh_env} are complete."
