#!/usr/bin/env bash
# apex-cutover-probe.sh [--info] <apex domain> <railway target> <verification name> <verification value>
# Read-only go / no-go before pointing the apex at Railway (infra/README.md). Usually fed by
# apex-position.sh, whose values come from the production state:
#   eval "$(bash infra/scripts/apex-position.sh)"
#   bash infra/scripts/apex-cutover-probe.sh gitfacet.com "$railway_target" "$verification_name" "$verification_value"
# Checks:
#   1. the _railway-verify TXT record is visible on public DNS (1.1.1.1) with the expected value;
#   2. /, /api/health and /sign-in, requested from the Railway target with the apex host name
#      (curl --connect-to <domain>:443:<target>:443 -k): no x-railway-fallback header, no 5xx,
#      /api/health 200 with the body only the web app produces ({"ok":true}, web/app/api/health),
#      and /sign-in 200.
# Exit 0: go. Exit 1: no go. With --info, prints the same report and always exits 0.
# infra-ci.yml runs it before any apply that points the apex at Railway and refuses on no go.
set -euo pipefail

info=0
if [[ ${1:-} == --info ]]; then
  info=1
  shift
fi
if (($# != 4)); then
  echo "usage: apex-cutover-probe.sh [--info] <apex domain> <railway target> <verification name> <verification value>" >&2
  exit 64
fi
domain=$1 target=$2 vname=$3 vvalue=$4
if [[ -z $target || -z $vvalue ]]; then
  echo "apex-cutover-probe: no Railway target or verification value (production not applied yet?): no go" >&2
  if ((info)); then exit 0; fi
  exit 1
fi
[[ -n $vname ]] || vname=_railway-verify
[[ $vname == *."$domain" ]] || vname=$vname.$domain

go=1
txt=$(dig +short TXT "$vname" @"${PROBE_RESOLVER:-1.1.1.1}" 2>/dev/null | tr -d '"' || true)
if grep -Fxq "$vvalue" <<<"$txt"; then
  echo "OK     TXT $vname = $vvalue"
else
  echo "NO GO  TXT $vname: expected $vvalue, seen: ${txt:-nothing}"
  go=0
fi
tmp=$(mktemp -d "${TMPDIR:-/tmp}/apex-probe.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
for path in / /api/health /sign-in; do
  : >"$tmp/headers"
  : >"$tmp/body"
  curl -sS -k -D "$tmp/headers" -o "$tmp/body" --max-time 20 \
    --connect-to "$domain:443:$target:443" "https://$domain$path" 2>/dev/null || true
  headers=$(tr -d '\r' <"$tmp/headers")
  code=$(awk 'NR == 1 {print $2}' <<<"$headers")
  fallback=$(grep -ci '^x-railway-fallback: *true' <<<"$headers" || true)
  verdict=OK note=''
  if [[ -z $code ]] || ((fallback > 0)) || [[ $code == 5* ]]; then
    verdict="NO GO"
  elif [[ $path != / && $code != 200 ]]; then
    verdict="NO GO"
  elif [[ $path == /api/health ]] && ! jq -e '.ok == true' >/dev/null 2>&1 <"$tmp/body"; then
    verdict="NO GO" note=', body is not {"ok":true}'
  fi
  [[ $verdict == OK ]] || go=0
  printf '%-6s https://%s%s via %s: HTTP %s%s%s\n' "$verdict" "$domain" "$path" "$target" "${code:-none}" \
    "$( ((fallback > 0)) && echo ', x-railway-fallback: true' || true)" "$note"
done
if ((go)); then
  echo "apex-cutover-probe: GO"
  exit 0
fi
echo "apex-cutover-probe: NO GO"
if ((info)); then exit 0; fi
exit 1
