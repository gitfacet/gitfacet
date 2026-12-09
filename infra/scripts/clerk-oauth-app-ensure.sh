#!/usr/bin/env bash
# clerk-oauth-app-ensure.sh
# Complète le client OAuth de la CLI créé par le fournisseur Clerk, qui n'envoie ni
# `redirect_uris` ni `pkce_required` : exige pkce_required=true et redirect_uris=[REDIRECT_URI].
# Code 1 si, après correction, l'un des deux champs diffère ou si le client n'est pas public.
# Entrées : CLERK_API_KEY, OAUTH_APPLICATION_ID, REDIRECT_URI, CLERK_API_URL (défaut api.clerk.com).
set -euo pipefail
: "${CLERK_API_KEY:?CLERK_API_KEY est vide}"
: "${OAUTH_APPLICATION_ID:?OAUTH_APPLICATION_ID est vide}"
: "${REDIRECT_URI:?REDIRECT_URI est vide}"
api=${CLERK_API_URL:-https://api.clerk.com}
url="$api/v1/oauth_applications/$OAUTH_APPLICATION_ID"

clerk() { # <méthode> [corps JSON]
  local hdr rc=0
  hdr=$(mktemp)
  chmod 600 "$hdr"
  printf 'Authorization: Bearer %s\n' "$CLERK_API_KEY" > "$hdr"
  local args=(-fsS --max-time 30 -X "$1" -H "@$hdr")
  if (($# > 1)); then args+=(-H 'Content-Type: application/json' --data-binary "$2"); fi
  curl "${args[@]}" "$url" || rc=$?
  rm -f "$hdr"
  return "$rc"
}

conforme() { # <objet> -> 0 si pkce et adresses conformes
  jq -e --arg r "$REDIRECT_URI" '.pkce_required == true and .redirect_uris == [$r]' <<<"$1" >/dev/null
}

app=$(clerk GET)
if ! conforme "$app"; then
  clerk PATCH "$(jq -cn --arg r "$REDIRECT_URI" '{pkce_required: true, redirect_uris: [$r]}')" >/dev/null
  echo "clerk-oauth-app-ensure : client $OAUTH_APPLICATION_ID corrigé (PKCE, adresse de retour)" >&2
  app=$(clerk GET)
fi
if ! conforme "$app"; then
  echo "clerk-oauth-app-ensure : pkce_required ou redirect_uris toujours incorrect après correction" >&2
  exit 1
fi
if ! jq -e '.public == true' <<<"$app" >/dev/null; then
  echo "clerk-oauth-app-ensure : le client n'est pas public (non modifiable après création)" >&2
  exit 1
fi
echo "clerk-oauth-app-ensure : client $OAUTH_APPLICATION_ID conforme" >&2
