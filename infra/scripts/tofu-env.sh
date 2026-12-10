#!/usr/bin/env bash
# shellcheck shell=bash
# À inclure par `source` avant tout `tofu`. Traduit les secrets présents dans l'environnement
# (secrets GitHub) en variables lues par OpenTofu et ses fournisseurs. N'affiche aucune valeur.
# Ne définit jamais RAILWAY_TOKEN : la CLI Railway lirait ce nom comme un jeton de projet.
set -euo pipefail

export TF_IN_AUTOMATION=1 TF_INPUT=0

if [[ -n ${RAILWAY_API_TOKEN:-} ]]; then export TF_VAR_railway_token=$RAILWAY_API_TOKEN; fi
if [[ -n ${CLERK_SECRET_KEY:-} ]]; then
  export CLERK_API_KEY=$CLERK_SECRET_KEY TF_VAR_clerk_secret_key=$CLERK_SECRET_KEY
fi
if [[ -n ${NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY:-} ]]; then
  export TF_VAR_clerk_publishable_key=$NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY
fi
if [[ -n ${CLOUDFLARE_API_TOKEN:-} ]]; then export TF_VAR_cloudflare_api_token=$CLOUDFLARE_API_TOKEN; fi
if [[ -n ${CLOUDFLARE_ZONE_ID:-} ]]; then export TF_VAR_cloudflare_zone_id=$CLOUDFLARE_ZONE_ID; fi
if [[ -n ${CLOUDFLARE_ACCOUNT_ID:-} ]]; then export TF_VAR_cloudflare_account_id=$CLOUDFLARE_ACCOUNT_ID; fi
if [[ -n ${GHCR_PULL_TOKEN:-} ]]; then export TF_VAR_ghcr_pull_token=$GHCR_PULL_TOKEN; fi
if [[ -n ${GHCR_PULL_USERNAME:-} ]]; then export TF_VAR_ghcr_pull_username=$GHCR_PULL_USERNAME; fi

if [[ -n ${INFRA_GITHUB_TOKEN:-} ]]; then
  export GITHUB_TOKEN=$INFRA_GITHUB_TOKEN
else
  export TF_VAR_manage_github=false
fi

if [[ -n ${GITHUB_APP_ID:-} ]]; then
  TF_VAR_github_app=$(jq -cn \
    --arg id "$GITHUB_APP_ID" \
    --arg private_key "${GITHUB_APP_PRIVATE_KEY:-}" \
    --arg webhook_secret "${GITHUB_APP_WEBHOOK_SECRET:-}" \
    --arg client_id "${GITHUB_APP_CLIENT_ID:-}" \
    --arg client_secret "${GITHUB_APP_CLIENT_SECRET:-}" \
    '{id: $id, private_key: $private_key, webhook_secret: $webhook_secret, client_id: $client_id, client_secret: $client_secret}')
  export TF_VAR_github_app
fi
