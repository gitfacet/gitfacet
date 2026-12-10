#!/usr/bin/env bash
# shellcheck shell=bash
# Shared helper to include via `source`:
#   railway_gql '<GraphQL query>' ['<JSON variables>']
# Writes the response `data` field (JSON) to stdout.
# Fails if HTTP status != 200 or if the response contains `errors` (Railway's API returns 200 even
# on error). Never logs the query or token; retries three times (exponential backoff) on 429 and 5xx.
#
# Inputs: RAILWAY_API_TOKEN (required), RAILWAY_GRAPHQL_ENDPOINT (default Railway API).
set -euo pipefail

railway_gql() {
  local query=$1 variables=${2:-'{}'}
  local endpoint=${RAILWAY_GRAPHQL_ENDPOINT:-https://backboard.railway.com/graphql/v2}
  if [[ -z ${RAILWAY_API_TOKEN:-} ]]; then
    echo "railway_gql: RAILWAY_API_TOKEN is empty" >&2
    return 1
  fi
  local body response hdr status attempt=0 delay=2
  body=$(jq -cn --arg q "$query" --argjson v "$variables" '{query: $q, variables: $v}')
  response=$(mktemp)
  hdr=$(mktemp)
  chmod 600 "$response" "$hdr"
  printf 'Authorization: Bearer %s\n' "$RAILWAY_API_TOKEN" > "$hdr"
  while :; do
    attempt=$((attempt + 1))
    # Pass the token via a 0600 header file so it never appears on the curl command line
    # or through a process substitution descriptor closed by a Bash array.
    status=$(curl -sS -o "$response" -w '%{http_code}' --max-time 60 \
      -H "@$hdr" \
      -H 'Content-Type: application/json' \
      --data-binary @- "$endpoint" <<<"$body") || status=000
    if [[ $status == 429 || $status == 5?? || $status == 000 ]] && ((attempt <= 3)); then
      sleep "$delay"
      delay=$((delay * 2))
      continue
    fi
    break
  done
  rm -f "$hdr"
  if [[ $status != 200 ]]; then
    echo "railway_gql: HTTP $status: $(jq -r '[.errors[]?.message] | join("; ")' "$response" 2>/dev/null || true)" >&2
    rm -f "$response"
    return 1
  fi
  if jq -e '(.errors // []) | length > 0' "$response" >/dev/null 2>&1; then
    echo "railway_gql: API error: $(jq -r '[.errors[].message] | join("; ")' "$response")" >&2
    rm -f "$response"
    return 1
  fi
  jq -c '.data' "$response"
  rm -f "$response"
}
