#!/usr/bin/env bash
# clerk-mint-git-token.sh <user_id> <modèle>
# Fabrique le jeton Git d'un compte de test : création d'une session par l'API Clerk (possible
# seulement sur une instance de test), puis jeton du modèle demandé. Affiche le jeton sur la
# sortie standard et rien d'autre. Entrées : CLERK_SECRET_KEY (doit commencer par sk_test_),
# CLERK_API_URL (défaut api.clerk.com).
set -euo pipefail
if (($# != 2)); then
  echo "usage : clerk-mint-git-token.sh <user_id> <modèle>" >&2
  exit 64
fi
: "${CLERK_SECRET_KEY:?CLERK_SECRET_KEY est vide}"
if [[ $CLERK_SECRET_KEY != sk_test_* ]]; then
  echo "clerk-mint-git-token : refusé, la clé n'est pas celle d'une instance de test (sk_test_…)" >&2
  exit 2
fi
api=${CLERK_API_URL:-https://api.clerk.com}

post() { # <chemin> <corps>
  local hdr rc=0
  hdr=$(mktemp)
  chmod 600 "$hdr"
  printf 'Authorization: Bearer %s\n' "$CLERK_SECRET_KEY" > "$hdr"
  curl -fsS --max-time 30 -X POST \
    -H "@$hdr" \
    -H 'Content-Type: application/json' --data-binary "$2" "$api$1" || rc=$?
  rm -f "$hdr"
  return "$rc"
}

session_id=$(post /v1/sessions "$(jq -cn --arg u "$1" '{user_id: $u}')" | jq -r '.id')
token=$(post "/v1/sessions/$session_id/tokens/$2" '{}' | jq -r '.jwt')
if [[ -z $token || $token == null ]]; then
  echo "clerk-mint-git-token : réponse sans jeton" >&2
  exit 1
fi
if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::add-mask::$token" >&2; fi
printf '%s\n' "$token"
