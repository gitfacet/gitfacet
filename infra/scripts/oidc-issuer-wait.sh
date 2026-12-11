#!/usr/bin/env bash
# oidc-issuer-wait.sh <issuer> [<seconds>] [<env>]
# Waits until <issuer>/.well-known/openid-configuration answers 200 with a JSON document whose
# "issuer" equals <issuer> exactly and whose https "jwks_uri" answers 200 too. That is what the
# SaaS gateway needs before its /ready endpoint (the Railway health check) can succeed.
# <issuer> is read as the gateway reads OIDC_ISSUER (trailing slashes removed). The advertised
# issuer must then match it character for character: tokens carry the advertised value in "iss"
# and the gateway checks "iss" against its configured issuer, so an advertised trailing slash
# would let /ready pass while every token is refused.
# Default wait: 300 seconds, polled every OIDC_WAIT_INTERVAL seconds (default 15). <env> (staging,
# production) only completes the timeout message with the bootstrap command to run.
# Exit 0 when ready, 1 on timeout (with resume instructions), 64 on bad usage.
# Reads no secret and sends no credential.
set -euo pipefail
if (($# < 1 || $# > 3)) || [[ -z $1 ]]; then
  echo "usage: oidc-issuer-wait.sh <issuer> [<seconds>] [<env>]" >&2
  exit 64
fi
issuer=$1
while [[ $issuer == */ ]]; do issuer=${issuer%/}; done
timeout_s=${2:-300}
env_name=${3:-}
if [[ -n $env_name && ! $env_name =~ ^[a-z0-9-]+$ ]]; then
  echo "oidc-issuer-wait: invalid <env>: $env_name" >&2
  exit 64
fi
env_name=${env_name:-<env>}
interval=${OIDC_WAIT_INTERVAL:-15}
if ! [[ $timeout_s =~ ^[0-9]{1,6}$ && $interval =~ ^[0-9]{1,6}$ ]] || ((10#$interval == 0)); then
  echo "oidc-issuer-wait: <seconds> and OIDC_WAIT_INTERVAL must be whole numbers (interval > 0)" >&2
  exit 64
fi
# Base 10 explicitly: a leading zero ("0300") must not be read as octal.
timeout_s=$((10#$timeout_s)) interval=$((10#$interval))
# The gateway only talks to an https issuer; plain http is accepted for local tests only.
if [[ $issuer != https://* && ${OIDC_WAIT_ALLOW_HTTP:-0} != 1 ]]; then
  echo "oidc-issuer-wait: the issuer must be an https URL: $issuer" >&2
  exit 64
fi
url=$issuer/.well-known/openid-configuration
curl_opts=(-sS --max-time 10 --proto '=https,http')

attempt() {
  local body advertised jwks code
  body=$(curl "${curl_opts[@]}" -f "$url" 2>&1) || { echo "  discovery: ${body:-no answer}"; return 1; }
  advertised=$(jq -r '.issuer // empty' <<<"$body" 2>/dev/null) || { echo "  discovery: not JSON"; return 1; }
  if [[ $advertised != "$issuer" ]]; then
    echo "  discovery: advertises issuer '${advertised:0:200}', expected '$issuer'"
    return 1
  fi
  jwks=$(jq -r '.jwks_uri // empty' <<<"$body")
  [[ -n $jwks ]] || { echo "  discovery: no jwks_uri"; return 1; }
  # The gateway refuses a jwks_uri that is not https (plain http only for local tests, with its
  # own switch so the tests can prove the refusal).
  if [[ $jwks != https://* && ${OIDC_WAIT_ALLOW_HTTP_JWKS:-0} != 1 ]]; then
    echo "  discovery: jwks_uri is not https: ${jwks:0:200}"
    return 1
  fi
  code=$(curl "${curl_opts[@]}" -o /dev/null -w '%{http_code}' "$jwks" 2>/dev/null) || code=000
  [[ $code == 200 ]] || { echo "  signing keys ($jwks): HTTP $code"; return 1; }
}

deadline=$(($(date +%s) + timeout_s))
n=0
while :; do
  n=$((n + 1))
  echo "oidc-issuer-wait: attempt $n on $url"
  if attempt; then
    echo "oidc-issuer-wait: OK ($issuer)"
    exit 0
  fi
  if (($(date +%s) + interval > deadline)); then
    break
  fi
  sleep "$interval"
done

resume="gh run rerun <run id> --failed"
if [[ -n ${GITHUB_RUN_ID:-} && -n ${GITHUB_REPOSITORY:-} ]]; then
  resume="gh run rerun $GITHUB_RUN_ID --failed --repo $GITHUB_REPOSITORY"
fi
msg="The OIDC issuer $issuer did not answer within ${timeout_s}s, so the gateway was NOT deployed (its /ready health check needs the issuer). \
The Clerk DNS records are in place. Have Clerk verify the domain and issue its certificates with \
'bash infra/bootstrap/clerk-instance.sh verify $env_name' (from a machine logged in to Clerk), then resume with: $resume"
if [[ -n ${GITHUB_ACTIONS:-} ]]; then
  echo "::error title=OIDC issuer not ready::$msg"
else
  echo "oidc-issuer-wait: $msg" >&2
fi
exit 1
