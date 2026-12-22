#!/usr/bin/env bash
# shellcheck shell=bash
# Source before running `tofu`. Maps environment secrets (GitHub secrets) to variables read by
# OpenTofu and its providers. Never prints any values.
# Never sets RAILWAY_TOKEN: the Railway CLI treats that name as a project-scoped token.
set -euo pipefail

export TF_IN_AUTOMATION=1 TF_INPUT=0

if [[ -n ${RAILWAY_API_TOKEN:-} ]]; then export TF_VAR_railway_token=$RAILWAY_API_TOKEN; fi
# Better Auth (web app sign-in and OIDC issuer; staging and prod).
if [[ -n ${BETTER_AUTH_SECRET:-} ]]; then export TF_VAR_better_auth_secret=$BETTER_AUTH_SECRET; fi
if [[ -n ${BETTER_AUTH_API_KEY:-} ]]; then export TF_VAR_better_auth_api_key=$BETTER_AUTH_API_KEY; fi
# Resend (transactional email over SMTP: a key per environment; DNS records from prod only).
if [[ -n ${RESEND_API_KEY:-} ]]; then export TF_VAR_resend_api_key=$RESEND_API_KEY; fi
if [[ -n ${RESEND_DKIM_PUBLIC_KEY:-} ]]; then export TF_VAR_resend_dkim_public_key=$RESEND_DKIM_PUBLIC_KEY; fi
if [[ -n ${RESEND_REGION:-} ]]; then export TF_VAR_resend_region=$RESEND_REGION; fi
if [[ -n ${GOOGLE_CLIENT_ID:-} ]]; then export TF_VAR_google_client_id=$GOOGLE_CLIENT_ID; fi
if [[ -n ${GOOGLE_CLIENT_SECRET:-} ]]; then export TF_VAR_google_client_secret=$GOOGLE_CLIENT_SECRET; fi
if [[ -n ${GITHUB_OAUTH_CLIENT_ID:-} ]]; then export TF_VAR_github_oauth_client_id=$GITHUB_OAUTH_CLIENT_ID; fi
if [[ -n ${GITHUB_OAUTH_CLIENT_SECRET:-} ]]; then export TF_VAR_github_oauth_client_secret=$GITHUB_OAUTH_CLIENT_SECRET; fi
# Invite-only beta: Slack bot for "request access", and GitFacet's own workspace (its admins run /admin).
if [[ -n ${SLACK_BOT_TOKEN:-} ]]; then export TF_VAR_slack_bot_token=$SLACK_BOT_TOKEN; fi
if [[ -n ${GITFACET_ADMIN_ORG_ID:-} ]]; then export TF_VAR_gitfacet_admin_org_id=$GITFACET_ADMIN_ORG_ID; fi
if [[ -n ${CLOUDFLARE_API_TOKEN:-} ]]; then export TF_VAR_cloudflare_api_token=$CLOUDFLARE_API_TOKEN; fi
if [[ -n ${CLOUDFLARE_ZONE_ID:-} ]]; then export TF_VAR_cloudflare_zone_id=$CLOUDFLARE_ZONE_ID; fi
if [[ -n ${GHCR_PULL_TOKEN:-} ]]; then export TF_VAR_ghcr_pull_token=$GHCR_PULL_TOKEN; fi
if [[ -n ${GHCR_PULL_USERNAME:-} ]]; then export TF_VAR_ghcr_pull_username=$GHCR_PULL_USERNAME; fi

if [[ -n ${INFRA_GITHUB_TOKEN:-} ]]; then
  export GITHUB_TOKEN=$INFRA_GITHUB_TOKEN
else
  export TF_VAR_manage_github=false
fi

gh_app_id=${GH_APP_ID:-${GITHUB_APP_ID:-}}
if [[ -n $gh_app_id ]]; then
  TF_VAR_github_app=$(jq -cn \
    --arg id "$gh_app_id" \
    --arg slug "${GH_APP_SLUG:-${GITHUB_APP_SLUG:-}}" \
    --arg private_key "${GH_APP_PRIVATE_KEY:-${GITHUB_APP_PRIVATE_KEY:-}}" \
    --arg webhook_secret "${GH_APP_WEBHOOK_SECRET:-${GITHUB_APP_WEBHOOK_SECRET:-}}" \
    --arg client_id "${GH_APP_CLIENT_ID:-${GITHUB_APP_CLIENT_ID:-}}" \
    --arg client_secret "${GH_APP_CLIENT_SECRET:-${GITHUB_APP_CLIENT_SECRET:-}}" \
    '{id: $id, slug: $slug, private_key: $private_key, webhook_secret: $webhook_secret, client_id: $client_id, client_secret: $client_secret}')
  export TF_VAR_github_app
fi

# Managed GitHub Storage App. GH_STORAGE_* is the GitHub Environment naming convention; the
# GITHUB_STORAGE_* fallback keeps local invocations compatible with the application settings.
github_storage_mode=${GH_STORAGE_MODE:-${GITHUB_STORAGE_MODE:-}}
github_storage_app_id=${GH_STORAGE_APP_ID:-${GITHUB_STORAGE_APP_ID:-}}
github_storage_app_private_key=${GH_STORAGE_APP_PRIVATE_KEY:-${GITHUB_STORAGE_APP_PRIVATE_KEY:-}}
github_storage_org=${GH_STORAGE_ORG:-${GITHUB_STORAGE_ORG:-}}
github_storage_installation_id=${GH_STORAGE_INSTALLATION_ID:-${GITHUB_STORAGE_INSTALLATION_ID:-}}
github_storage_pool=${GH_STORAGE_POOL:-${GITHUB_STORAGE_POOL:-}}
github_storage_mutation_concurrency=${GH_STORAGE_MUTATION_CONCURRENCY:-${GITHUB_STORAGE_MUTATION_CONCURRENCY:-}}
github_storage_mutation_min_interval_ms=${GH_STORAGE_MUTATION_MIN_INTERVAL_MS:-${GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS:-}}
github_storage_max_retries=${GH_STORAGE_MAX_RETRIES:-${GITHUB_STORAGE_MAX_RETRIES:-}}
if [[ -n $github_storage_mode ]]; then export TF_VAR_github_storage_mode=$github_storage_mode; fi
if [[ -n $github_storage_app_id ]]; then export TF_VAR_github_storage_app_id=$github_storage_app_id; fi
if [[ -n $github_storage_app_private_key ]]; then export TF_VAR_github_storage_app_private_key=$github_storage_app_private_key; fi
if [[ -n $github_storage_org ]]; then export TF_VAR_github_storage_org=$github_storage_org; fi
if [[ -n $github_storage_installation_id ]]; then export TF_VAR_github_storage_installation_id=$github_storage_installation_id; fi
if [[ -n $github_storage_pool ]]; then export TF_VAR_github_storage_pool=$github_storage_pool; fi
if [[ -n $github_storage_mutation_concurrency ]]; then export TF_VAR_github_storage_mutation_concurrency=$github_storage_mutation_concurrency; fi
if [[ -n $github_storage_mutation_min_interval_ms ]]; then export TF_VAR_github_storage_mutation_min_interval_ms=$github_storage_mutation_min_interval_ms; fi
if [[ -n $github_storage_max_retries ]]; then export TF_VAR_github_storage_max_retries=$github_storage_max_retries; fi

# A partial CI App must never enable GitHub mode. Clear prior exports when re-sourcing.
unset TF_VAR_github_ci_app TF_VAR_github_ci_oidc_audience
case ${GH_CI_MODE:-${GITHUB_CI_MODE:-}} in
  disabled) ;;
  '' | github)
    github_ci_app_id=${GH_CI_APP_ID:-${GITHUB_CI_APP_ID:-}}
    github_ci_app_slug=${GH_CI_APP_SLUG:-${GITHUB_CI_APP_SLUG:-}}
    github_ci_app_private_key=${GH_CI_APP_PRIVATE_KEY:-${GITHUB_CI_APP_PRIVATE_KEY:-}}
    github_ci_app_client_id=${GH_CI_APP_CLIENT_ID:-${GITHUB_CI_APP_CLIENT_ID:-}}
    github_ci_app_client_secret=${GH_CI_APP_CLIENT_SECRET:-${GITHUB_CI_APP_CLIENT_SECRET:-}}
    github_ci_missing=()
    [[ -n $github_ci_app_id ]] || github_ci_missing+=(GH_CI_APP_ID)
    [[ -n $github_ci_app_slug ]] || github_ci_missing+=(GH_CI_APP_SLUG)
    [[ -n $github_ci_app_private_key ]] || github_ci_missing+=(GH_CI_APP_PRIVATE_KEY)
    [[ -n $github_ci_app_client_id ]] || github_ci_missing+=(GH_CI_APP_CLIENT_ID)
    [[ -n $github_ci_app_client_secret ]] || github_ci_missing+=(GH_CI_APP_CLIENT_SECRET)
    if ((${#github_ci_missing[@]} == 0)); then
      TF_VAR_github_ci_app=$(jq -cn \
        --arg id "$github_ci_app_id" --arg slug "$github_ci_app_slug" \
        --arg private_key "$github_ci_app_private_key" --arg client_id "$github_ci_app_client_id" \
        --arg client_secret "$github_ci_app_client_secret" '$ARGS.named')
      export TF_VAR_github_ci_app
      github_ci_audience=${GH_CI_OIDC_AUDIENCE:-${GITHUB_CI_OIDC_AUDIENCE:-}}
      if [[ -n $github_ci_audience ]]; then export TF_VAR_github_ci_oidc_audience=$github_ci_audience; fi
    elif ((${#github_ci_missing[@]} < 5)); then
      echo "Warning: GitHub CI disabled; missing ${github_ci_missing[*]}" >&2
    fi
    ;;
  *) echo "GH_CI_MODE must be empty, github or disabled" >&2; return 1 ;;
esac

# Signs the identity tokens of CI jobs: needed by managed CI and by external runner pools.
unset TF_VAR_ci_job_oidc_private_key TF_VAR_fly_api_token TF_VAR_fly_ci_org TF_VAR_fly_ci_runner_image \
  TF_VAR_fly_ci_region TF_VAR_fly_ci_oidc_audience
if [[ -n ${CI_JOB_OIDC_PRIVATE_KEY:-} ]]; then export TF_VAR_ci_job_oidc_private_key=$CI_JOB_OIDC_PRIVATE_KEY; fi
# As above, a partial configuration leaves managed CI off.
case ${FLY_CI_MODE:-} in
  disabled) ;;
  '' | fly)
    fly_ci_missing=()
    for fly_ci_name in FLY_API_TOKEN FLY_CI_ORG FLY_CI_RUNNER_IMAGE; do
      [[ -n ${!fly_ci_name:-} ]] || fly_ci_missing+=("$fly_ci_name")
    done
    if ((${#fly_ci_missing[@]} < 3)) && [[ -z ${CI_JOB_OIDC_PRIVATE_KEY:-} ]]; then fly_ci_missing+=(CI_JOB_OIDC_PRIVATE_KEY); fi
    if ((${#fly_ci_missing[@]} == 0)); then
      export TF_VAR_fly_api_token=$FLY_API_TOKEN TF_VAR_fly_ci_org=$FLY_CI_ORG TF_VAR_fly_ci_runner_image=$FLY_CI_RUNNER_IMAGE
      export TF_VAR_fly_ci_region=${FLY_CI_REGION:-} TF_VAR_fly_ci_oidc_audience=${FLY_CI_OIDC_AUDIENCE:-}
    elif [[ -n ${FLY_CI_MODE:-} || -n ${FLY_API_TOKEN:-}${FLY_CI_ORG:-}${FLY_CI_RUNNER_IMAGE:-} ]]; then
      echo "Warning: managed CI disabled; missing ${fly_ci_missing[*]}" >&2
    fi
    ;;
  *) echo "FLY_CI_MODE must be empty, fly or disabled" >&2; return 1 ;;
esac
