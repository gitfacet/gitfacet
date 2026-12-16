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
