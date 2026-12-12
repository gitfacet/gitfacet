#!/usr/bin/env bash
# smoke-deployed.sh <url> [<expected issuer>] [<expected client>]
# Secret-free check of a deployed gateway. Retries up to SMOKE_TIMEOUT seconds
# (default 600: DNS and TLS certificate provisioning can take time):
#   1. when SMOKE_EXPECT_LANDING is enabled, GET / and HEAD / return the landing response;
#      all runs also require /healthz and /ready to return 200;
#   2. /.well-known/oauth-protected-resource: valid JSON mentioning expected issuer and client;
#   3. anonymous git ls-remote: auth refusal (401), never any content;
#   4. valid certificate for the requested hostname (curl without -k).
# Without a URL (or SMOKE_URL): SKIP, exit 0.
set -euo pipefail
url=${1:-${SMOKE_URL:-}}
issuer=${2:-${SMOKE_EXPECTED_ISSUER:-}}
client=${3:-${SMOKE_EXPECTED_CLIENT_ID:-}}
expect_landing=${SMOKE_EXPECT_LANDING:-0}
case "$expect_landing" in
  0|1|false|true) ;;
  *) echo "invalid SMOKE_EXPECT_LANDING=$expect_landing (use 0/false or 1/true)" >&2; exit 2 ;;
esac
if [[ -z $url ]]; then
  echo "SKIP smoke-deployed: no URL (argument or SMOKE_URL)"
  exit 0
fi
url=${url%/}
timeout_s=${SMOKE_TIMEOUT:-600}
interval=${SMOKE_INTERVAL:-15}
repo_path=${SMOKE_REPO_PATH:-/smoke-check/probe.git}
curl_opts=(-sS --max-time 20 --proto '=https,http')

attempt() {
  local code body
  if [[ $expect_landing == 1 || $expect_landing == true ]]; then
    body=$(curl "${curl_opts[@]}" -w $'\n%{http_code}' "$url/") || { echo "  /: connection or certificate failure"; return 1; }
    code=${body##*$'\n'}
    body=${body%$'\n'*}
    [[ $code == 200 ]] || { echo "  /: HTTP $code"; return 1; }
    grep -Fxq 'GitFacet Git gateway' <<<"$body" || { echo "  /: unexpected gateway landing response"; return 1; }
    code=$(curl "${curl_opts[@]}" -I -o /dev/null -w '%{http_code}' "$url/") || { echo "  HEAD /: connection or certificate failure"; return 1; }
    [[ $code == 200 ]] || { echo "  HEAD /: HTTP $code"; return 1; }
  fi
  for p in /healthz /ready; do
    code=$(curl "${curl_opts[@]}" -o /dev/null -w '%{http_code}' "$url$p") || { echo "  $p: connection or certificate failure"; return 1; }
    [[ $code == 200 ]] || { echo "  $p: HTTP $code"; return 1; }
  done
  body=$(curl "${curl_opts[@]}" -f "$url/.well-known/oauth-protected-resource") || { echo "  discovery: unavailable"; return 1; }
  jq -e . >/dev/null <<<"$body" || { echo "  discovery: invalid JSON"; return 1; }
  if [[ -n $issuer ]] && ! jq -e --arg i "$issuer" '[.. | strings] | index($i)' >/dev/null <<<"$body"; then
    echo "  discovery: issuer $issuer missing"; return 1
  fi
  if [[ -n $client ]] && ! jq -e --arg c "$client" '[.. | strings] | index($c)' >/dev/null <<<"$body"; then
    echo "  discovery: client $client missing"; return 1
  fi
  code=$(curl "${curl_opts[@]}" -o /dev/null -w '%{http_code}' "$url${repo_path%/}/info/refs?service=git-upload-pack")
  [[ $code == 401 ]] || { echo "  anonymous info/refs: HTTP $code (expected 401)"; return 1; }
  local out rc=0
  out=$(GIT_TERMINAL_PROMPT=0 GIT_ASKPASS=/bin/false git -c credential.helper= ls-remote "$url${repo_path}" 2>&1) || rc=$?
  if ((rc == 0)) || grep -Eq '^[0-9a-f]{40}' <<<"$out"; then
    echo "  anonymous git ls-remote: content served"; return 1
  fi
  if [[ $url == https://* ]]; then
    curl "${curl_opts[@]}" -o /dev/null "$url/healthz" || { echo "  invalid certificate"; return 1; }
  else
    echo "  (http URL: skipping certificate check)"
  fi
  return 0
}

deadline=$(($(date +%s) + timeout_s))
n=0
while :; do
  n=$((n + 1))
  echo "smoke-deployed: attempt $n on $url"
  if attempt; then
    echo "smoke-deployed: OK ($url)"
    exit 0
  fi
  if (($(date +%s) + interval > deadline)); then
    echo "smoke-deployed: FAIL after ${timeout_s}s ($url)" >&2
    exit 1
  fi
  sleep "$interval"
done
