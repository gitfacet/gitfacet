#!/usr/bin/env bash
# verify-production-web.sh: web app check of cd-saas.yml (verify-production), by apex position.
# Inputs (from apex-position.sh): APEX_MODE (empty when the position could not be read),
# RAILWAY_TARGET, VERIFICATION_NAME, VERIFICATION_VALUE; WEB_DOMAIN (default gitfacet.com).
# - APEX_MODE=railway: the public front must be the web app: https://<domain>/api/health answers
#   200 with {"ok":true} (a body only web/app/api/health produces, unlike a static site answering
#   200 everywhere) and /sign-in answers 200. Otherwise the job fails, which triggers the rollback.
# - APEX_MODE=pages: the public name still serves the former Pages site, so it is not checked; the
#   web service is probed through the Railway edge with the apex host name, for information only,
#   and the summary says that the public front is not cut over yet.
# - APEX_MODE empty (position unknown: state database unreachable): the public front is checked as
#   for railway, but a failure is only a warning. A failure cannot be pinned on this deployment
#   when the apex may still point at Pages, and a rollback must only follow a proven breakage.
set -euo pipefail

domain=${WEB_DOMAIN:-gitfacet.com}
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
mode=${APEX_MODE:-}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/verify-web.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

public_front() { # prints the reason and returns 1 when the public front is not the web app
  local health signin
  health=$(curl -sS -o "$tmp/health" -w '%{http_code}' --max-time 30 "https://$domain/api/health" || true)
  if [[ $health != 200 ]] || ! jq -e '.ok == true' >/dev/null 2>&1 <"$tmp/health"; then
    echo "https://$domain/api/health: HTTP $health, body $(head -c 200 "$tmp/health" 2>/dev/null | tr -d '\n') (expected 200 {\"ok\":true})"
    return 1
  fi
  signin=$(curl -sS -o /dev/null -w '%{http_code}' --max-time 30 "https://$domain/sign-in" || true)
  if [[ $signin != 200 ]]; then
    echo "https://$domain/sign-in: HTTP $signin (expected 200)"
    return 1
  fi
  echo "https://$domain/api/health {\"ok\":true} and /sign-in 200"
}

case $mode in
  railway)
    if ! out=$(public_front); then
      echo "::error::web app not served on the apex (apex_mode = railway): $out"
      exit 1
    fi
    echo "$out (apex on Railway)" | tee -a "$summary"
    ;;
  pages)
    echo "::notice::Public front not cut over yet: https://$domain still serves the former Pages site (apex_mode = pages); its check is skipped."
    {
      echo "### Web app: public front not cut over yet"
      echo "https://$domain still points at the former Pages site (apex_mode = pages), so it is not checked."
      echo "Edge probe of the production web service (information only, not a failure):"
      echo '```'
    } >>"$summary"
    bash "$here/apex-cutover-probe.sh" --info "$domain" "${RAILWAY_TARGET:-}" "${VERIFICATION_NAME:-}" \
      "${VERIFICATION_VALUE:-}" 2>&1 | tee -a "$summary"
    echo '```' >>"$summary"
    ;;
  *)
    if out=$(public_front); then
      echo "$out (apex position unknown)" | tee -a "$summary"
    else
      echo "::warning::apex position unknown (state database not read), so this is not a failure: $out"
      {
        echo "### Web app: apex position unknown"
        echo "The state database could not be read, so the public front could not be judged: $out"
      } >>"$summary"
    fi
    ;;
esac
