#!/usr/bin/env bash
# Health smoke test for the deployed landing page (site/, nginx):
#   1. <URL>/healthz responds 200 (retries: SMOKE_RETRIES times, SMOKE_SLEEP seconds apart);
#   2. <URL>/ responds 200, with Content-Security-Policy and X-Frame-Options: DENY headers,
#      and contains "GitFacet" and "Coding agent as company brain";
#   3. every /_astro/… asset referenced by the page (href= or src=) responds 200;
#   4. www redirect: <SITE_REDIRECT_FROM>/ and <SITE_REDIRECT_FROM>/healthz?smoke=1 answer 301 with
#      Location <URL>/ and <URL>/healthz?smoke=1 (path and query string kept), without following it.
#      SITE_REDIRECT_FROM defaults to https://www.gitfacet.com when URL is the production
#      https://gitfacet.com, and is disabled otherwise (local or non-production URL). Set it to
#      another origin to check that one, or to an empty value to skip the check.
# Usage: bash tests/e2e/smoke-site.sh [URL]   (default https://gitfacet.com)
# Compatible with bash 3.2 (macOS): no mapfile, no associative arrays, no ${var,,}.
set -euo pipefail

base=${1:-https://gitfacet.com}
base=${base%/}
if [ "$base" = https://gitfacet.com ]; then
  redirect_from=${SITE_REDIRECT_FROM-https://www.gitfacet.com}
else
  redirect_from=${SITE_REDIRECT_FROM-}
fi
redirect_from=${redirect_from%/}
retries=${SMOKE_RETRIES:-30}
pause=${SMOKE_SLEEP:-5}

work=$(mktemp -d "${TMPDIR:-/tmp}/gf-smoke-site.XXXXXX")
trap 'rm -rf "$work"' EXIT

failures=0
ok() { echo "OK     $*"; }
ko() {
  echo "FAIL   $*" >&2
  failures=$((failures + 1))
}

# <url> -> HTTP status code (000 if unreachable); body in $work/body, headers in $work/headers.
fetch() {
  local c
  : >"$work/body"
  : >"$work/headers"
  c=$(curl -sS --max-time 20 -o "$work/body" -D "$work/headers" -w '%{http_code}' "$1" 2>/dev/null) || true
  echo "${c:-000}"
}

# 1. /healthz, with retries (deployment may still be rolling out).
code=000
i=1
while [ "$i" -le "$retries" ]; do
  code=$(fetch "$base/healthz")
  [ "$code" = 200 ] && break
  echo "waiting for $base/healthz (attempt $i/$retries, status $code)"
  i=$((i + 1))
  [ "$i" -le "$retries" ] && sleep "$pause"
done
if [ "$code" != 200 ]; then
  echo "FAIL   $base/healthz: status $code after $retries attempts" >&2
  exit 1
fi
ok "/healthz: 200"

# 2. Landing page.
code=$(fetch "$base/")
if [ "$code" = 200 ]; then ok "/: 200"; else ko "/: status $code"; fi
cp "$work/body" "$work/index.html"

if grep -qi '^content-security-policy:' "$work/headers"; then
  ok "header Content-Security-Policy present"
else
  ko "header Content-Security-Policy missing"
fi
if grep -Eqi '^x-frame-options:[[:space:]]*deny[[:space:]]*$' "$work/headers"; then
  ok "header X-Frame-Options: DENY present"
else
  ko "header X-Frame-Options: DENY missing"
fi
for needle in 'GitFacet' 'Coding agent as company brain'; do
  if grep -Fq "$needle" "$work/index.html"; then
    ok "page: '$needle' present"
  else
    ko "page: '$needle' missing"
  fi
done

# 3. /_astro/ assets referenced by the page.
grep -Eo '(href|src)=["'\'']?/_astro/[^"'\'' >]+' "$work/index.html" |
  sed -E 's/^(href|src)=["'\'']?//' | sort -u >"$work/assets" || true
if [ ! -s "$work/assets" ]; then
  ko "no /_astro/ asset referenced by the page"
fi
while IFS= read -r asset; do
  [ -n "$asset" ] || continue
  code=$(fetch "$base$asset")
  if [ "$code" = 200 ]; then ok "$asset: 200"; else ko "$asset: status $code"; fi
done <"$work/assets"

# 4. www redirect -> canonical address (never followed: the response itself is checked).
# <url> -> HTTP code; Location header (CR removed) in $work/location.
fetch_no_follow() {
  local c
  : >"$work/headers"
  c=$(curl -sS --max-time 20 -o /dev/null -D "$work/headers" -w '%{http_code}' "$1" 2>/dev/null) || true
  tr -d '\r' <"$work/headers" | sed -n 's/^[Ll][Oo][Cc][Aa][Tt][Ii][Oo][Nn]:[[:space:]]*//p' | tail -n 1 >"$work/location"
  echo "${c:-000}"
}
if [ -n "$redirect_from" ]; then
  for suffix in / '/healthz?smoke=1'; do
    code=$(fetch_no_follow "$redirect_from$suffix")
    location=$(cat "$work/location")
    if [ "$code" = 301 ] && [ "$location" = "$base$suffix" ]; then
      ok "$redirect_from$suffix: 301 -> $location"
    else
      ko "$redirect_from$suffix: status $code, Location '$location' (expected 301 -> $base$suffix)"
    fi
  done
else
  echo "SKIP   www redirect (SITE_REDIRECT_FROM empty or non-production URL)"
fi

if [ "$failures" -gt 0 ]; then
  echo "smoke-site: $failures failure(s) on $base" >&2
  exit 1
fi
echo "smoke-site: all OK on $base"
