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
#                         nobody can verify an email. Without RESEND_API_KEY: a warning.
#   RESEND_DKIM_PUBLIC_KEY  production only, with RESEND_API_KEY: the DKIM TXT value Resend shows for
#                         gitfacet.com ("p=..."), so envs/prod publishes the domain's DNS records.
#                         Staging sends from the same domain and publishes nothing.
#   AUTH_CHECK_LIVE=1     also check that Resend accepts RESEND_API_KEY: an SMTP login on the relay
#                         (AUTH only, no message), which a key restricted to sending passes too. A
#                         refused login fails the check: the web app would answer "code sent" while
#                         every email is refused. No answer (relay unreachable, timeout) is only a
#                         warning, so an outage at Resend does not block a deploy.
#   RESEND_SMTP_URL       relay checked by AUTH_CHECK_LIVE (default smtps://smtp.resend.com:465).
#   GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET  both or neither ("Continue with Google").
#   GITHUB_OAUTH_CLIENT_ID, GITHUB_OAUTH_CLIENT_SECRET  both or neither ("Continue with GitHub").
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
if [[ -z ${RESEND_API_KEY:-} && -n ${BETTER_AUTH_API_KEY:-} ]]; then
  echo "::warning title=Sign-in settings (${gh_env})::RESEND_API_KEY is not set: emails go through Better Auth Infrastructure, whose free plan sends none."
fi
if [[ $env_name == production && -n ${RESEND_API_KEY:-} ]]; then
  dkim=${RESEND_DKIM_PUBLIC_KEY:-}
  if [[ -z $dkim ]]; then
    problems+=("RESEND_DKIM_PUBLIC_KEY is not set (Resend, Domains, the TXT value of resend._domainkey)")
  elif [[ $dkim != p=* ]]; then
    problems+=("RESEND_DKIM_PUBLIC_KEY must be the TXT value of resend._domainkey, starting with \"p=\"")
  fi
fi
# Live Resend key check (cd-saas deploy jobs): SMTP login on the relay, then NOOP; no message is
# sent. The key travels in a curl config read from stdin, never in argv. curl exit 67 = login
# refused; any other failure means no answer and is only a warning.
if [[ ${AUTH_CHECK_LIVE:-0} == 1 && -n ${RESEND_API_KEY:-} ]]; then
  key=${RESEND_API_KEY//\\/\\\\}
  key=${key//\"/\\\"}
  rc=0
  printf 'user = "resend:%s"\n' "$key" |
    curl -sS --max-time 20 -K - -X NOOP "${RESEND_SMTP_URL:-smtps://smtp.resend.com:465}" >/dev/null 2>&1 || rc=$?
  unset key
  case "$rc" in
    0) echo "Resend accepts RESEND_API_KEY of ${gh_env} (SMTP login)." ;;
    67)
      problems+=("RESEND_API_KEY is refused by Resend at SMTP login, so no sign-in code, verification code or invitation can be sent (replace it with a Resend key with sending access and bump secrets_version)")
      ;;
    *) echo "::warning title=Sign-in settings (${gh_env})::Could not reach the Resend SMTP relay to confirm RESEND_API_KEY (curl exit $rc)." ;;
  esac
fi
if [[ -n ${GOOGLE_CLIENT_ID:-} && -z ${GOOGLE_CLIENT_SECRET:-} ]] || [[ -z ${GOOGLE_CLIENT_ID:-} && -n ${GOOGLE_CLIENT_SECRET:-} ]]; then
  problems+=("GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET must be set together")
fi
if [[ -n ${GITHUB_OAUTH_CLIENT_ID:-} && -z ${GITHUB_OAUTH_CLIENT_SECRET:-} ]] || [[ -z ${GITHUB_OAUTH_CLIENT_ID:-} && -n ${GITHUB_OAUTH_CLIENT_SECRET:-} ]]; then
  problems+=("GITHUB_OAUTH_CLIENT_ID and GITHUB_OAUTH_CLIENT_SECRET must be set together")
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
