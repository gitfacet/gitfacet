#!/usr/bin/env bash
# verify-production-web.sh: web app check of cd-saas.yml (verify-production), by apex position.
# Inputs (from apex-position.sh): APEX_MODE, RAILWAY_TARGET, VERIFICATION_NAME, VERIFICATION_VALUE;
# WEB_DOMAIN (default gitfacet.com).
# - APEX_MODE=railway: https://<domain>/sign-in must answer 200 (mandatory, as before the switch).
# - otherwise (pages): the public name still serves the former Pages site, so it is not checked;
#   the web service is probed through the Railway edge with the apex host name, for information
#   only (Railway may not route a custom domain before its CNAME points at it), and the summary
#   says that the public front is not cut over yet.
set -euo pipefail

domain=${WEB_DOMAIN:-gitfacet.com}
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

if [[ ${APEX_MODE:-pages} == railway ]]; then
  code=$(curl -sS -o /dev/null -w '%{http_code}' --max-time 30 "https://$domain/sign-in" || true)
  if [[ $code != 200 ]]; then
    echo "::error::https://$domain/sign-in: HTTP $code"
    exit 1
  fi
  echo "https://$domain/sign-in: HTTP 200 (apex on Railway)" | tee -a "$summary"
  exit 0
fi

echo "::notice::Public front not cut over yet: https://$domain still serves the former Pages site (apex_mode = ${APEX_MODE:-pages}); its check is skipped."
{
  echo "### Web app: public front not cut over yet"
  echo "https://$domain still points at the former Pages site (apex_mode = ${APEX_MODE:-pages}), so it is not checked."
  echo "Edge probe of the production web service (information only, not a failure):"
  echo '```'
} >>"$summary"
bash "$here/apex-cutover-probe.sh" --info "$domain" "${RAILWAY_TARGET:-}" "${VERIFICATION_NAME:-}" \
  "${VERIFICATION_VALUE:-}" 2>&1 | tee -a "$summary"
echo '```' >>"$summary"
