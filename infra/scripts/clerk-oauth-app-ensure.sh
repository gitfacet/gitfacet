#!/usr/bin/env bash
# clerk-oauth-app-ensure.sh
# Completes the CLI OAuth client created by the Clerk provider, which sets neither `redirect_uris`
# nor `pkce_required`: enforces pkce_required=true and redirect_uris=[REDIRECT_URI].
# Exits 1 if either field still differs after patching or if the client is not public.
# Inputs: CLERK_API_KEY, OAUTH_APPLICATION_ID, REDIRECT_URI, CLERK_API_URL (default api.clerk.com).
set -euo pipefail
: "${CLERK_API_KEY:?CLERK_API_KEY is empty}"
: "${OAUTH_APPLICATION_ID:?OAUTH_APPLICATION_ID is empty}"
: "${REDIRECT_URI:?REDIRECT_URI is empty}"
api=${CLERK_API_URL:-https://api.clerk.com}
url="$api/v1/oauth_applications/$OAUTH_APPLICATION_ID"

clerk() { # <method> [JSON body]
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

compliant() { # <object> -> 0 if pkce and redirect_uris match
  jq -e --arg r "$REDIRECT_URI" '.pkce_required == true and .redirect_uris == [$r]' <<<"$1" >/dev/null
}

app=$(clerk GET)
if ! compliant "$app"; then
  clerk PATCH "$(jq -cn --arg r "$REDIRECT_URI" '{pkce_required: true, redirect_uris: [$r]}')" >/dev/null
  echo "clerk-oauth-app-ensure: updated client $OAUTH_APPLICATION_ID (PKCE, redirect URI)" >&2
  app=$(clerk GET)
fi
if ! compliant "$app"; then
  echo "clerk-oauth-app-ensure: pkce_required or redirect_uris still incorrect after update" >&2
  exit 1
fi
if ! jq -e '.public == true' <<<"$app" >/dev/null; then
  echo "clerk-oauth-app-ensure: client is not public (cannot be changed after creation)" >&2
  exit 1
fi
echo "clerk-oauth-app-ensure: client $OAUTH_APPLICATION_ID compliant" >&2
