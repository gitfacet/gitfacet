#!/usr/bin/env bash
# smoke-deployed.sh <adresse> [<émetteur attendu>] [<client attendu>]
# Vérification sans secret d'une passerelle déployée. Réessaie jusqu'à SMOKE_TIMEOUT secondes
# (défaut 600 : DNS et certificat peuvent tarder) :
#   1. GET /healthz et /ready : 200 ;
#   2. /.well-known/oauth-protected-resource : JSON, citant l'émetteur et le client attendus ;
#   3. git ls-remote sans identité : refus d'authentification (401), jamais de contenu ;
#   4. certificat valide pour le nom demandé (curl sans -k).
# Sans adresse (ni SMOKE_URL) : SKIP, code 0.
set -euo pipefail
url=${1:-${SMOKE_URL:-}}
issuer=${2:-${SMOKE_EXPECTED_ISSUER:-}}
client=${3:-${SMOKE_EXPECTED_CLIENT_ID:-}}
if [[ -z $url ]]; then
  echo "SKIP smoke-deployed : aucune adresse (argument ou SMOKE_URL)"
  exit 0
fi
url=${url%/}
timeout_s=${SMOKE_TIMEOUT:-600}
interval=${SMOKE_INTERVAL:-15}
repo_path=${SMOKE_REPO_PATH:-/smoke-check/probe.git}
curl_opts=(-sS --max-time 20 --proto '=https,http')

attempt() {
  local code body
  for p in /healthz /ready; do
    code=$(curl "${curl_opts[@]}" -o /dev/null -w '%{http_code}' "$url$p") || { echo "  $p : échec de connexion ou de certificat"; return 1; }
    [[ $code == 200 ]] || { echo "  $p : HTTP $code"; return 1; }
  done
  body=$(curl "${curl_opts[@]}" -f "$url/.well-known/oauth-protected-resource") || { echo "  découverte : indisponible"; return 1; }
  jq -e . >/dev/null <<<"$body" || { echo "  découverte : JSON invalide"; return 1; }
  if [[ -n $issuer ]] && ! jq -e --arg i "$issuer" '[.. | strings] | index($i)' >/dev/null <<<"$body"; then
    echo "  découverte : émetteur $issuer absent"; return 1
  fi
  if [[ -n $client ]] && ! jq -e --arg c "$client" '[.. | strings] | index($c)' >/dev/null <<<"$body"; then
    echo "  découverte : client $client absent"; return 1
  fi
  code=$(curl "${curl_opts[@]}" -o /dev/null -w '%{http_code}' "$url${repo_path%/}/info/refs?service=git-upload-pack")
  [[ $code == 401 ]] || { echo "  info/refs sans identité : HTTP $code (401 attendu)"; return 1; }
  local out rc=0
  out=$(GIT_TERMINAL_PROMPT=0 GIT_ASKPASS=/bin/false git -c credential.helper= ls-remote "$url${repo_path}" 2>&1) || rc=$?
  if ((rc == 0)) || grep -Eq '^[0-9a-f]{40}' <<<"$out"; then
    echo "  git ls-remote sans identité : contenu servi"; return 1
  fi
  if [[ $url == https://* ]]; then
    curl "${curl_opts[@]}" -o /dev/null "$url/healthz" || { echo "  certificat invalide"; return 1; }
  else
    echo "  (adresse http : pas de contrôle de certificat)"
  fi
  return 0
}

deadline=$(($(date +%s) + timeout_s))
n=0
while :; do
  n=$((n + 1))
  echo "smoke-deployed : essai $n sur $url"
  if attempt; then
    echo "smoke-deployed : OK ($url)"
    exit 0
  fi
  if (($(date +%s) + interval > deadline)); then
    echo "smoke-deployed : ÉCHEC après ${timeout_s} s ($url)" >&2
    exit 1
  fi
  sleep "$interval"
done
