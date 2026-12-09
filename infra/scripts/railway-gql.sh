#!/usr/bin/env bash
# shellcheck shell=bash
# Fonction partagée, à inclure par `source` :
#   railway_gql '<requête GraphQL>' ['<variables JSON>']
# Écrit le champ `data` de la réponse (JSON) sur la sortie standard.
# Échoue si le code HTTP n'est pas 200 ou si la réponse contient `errors` (l'API Railway répond
# 200 même en erreur). N'écrit jamais la requête ni le jeton ; réessaie trois fois (attente
# croissante) sur 429 et 5xx.
#
# Entrées : RAILWAY_API_TOKEN (obligatoire), RAILWAY_GRAPHQL_ENDPOINT (défaut API Railway).
set -euo pipefail

railway_gql() {
  local query=$1 variables=${2:-'{}'}
  local endpoint=${RAILWAY_GRAPHQL_ENDPOINT:-https://backboard.railway.com/graphql/v2}
  if [[ -z ${RAILWAY_API_TOKEN:-} ]]; then
    echo "railway_gql: RAILWAY_API_TOKEN est vide" >&2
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
    # Le jeton passe par un fichier d'en-têtes 0600 : il n'apparaît jamais dans la ligne
    # de commande de curl ni via un descripteur fermé par tableau Bash.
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
    echo "railway_gql: HTTP $status : $(jq -r '[.errors[]?.message] | join("; ")' "$response" 2>/dev/null || true)" >&2
    rm -f "$response"
    return 1
  fi
  if jq -e '(.errors // []) | length > 0' "$response" >/dev/null 2>&1; then
    echo "railway_gql: erreur API : $(jq -r '[.errors[].message] | join("; ")' "$response")" >&2
    rm -f "$response"
    return 1
  fi
  jq -c '.data' "$response"
  rm -f "$response"
}
