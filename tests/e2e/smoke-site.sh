#!/usr/bin/env bash
# Test de santé de la landing déployée (site/, nginx) :
#   1. <URL>/healthz répond 200 (réessais : SMOKE_RETRIES fois, SMOKE_SLEEP secondes d'écart) ;
#   2. <URL>/ répond 200, avec les en-têtes Content-Security-Policy et X-Frame-Options: DENY,
#      et contient « GitFacet » et « Coding agent as company brain » ;
#   3. chaque fichier /_astro/… cité par la page (href= ou src=) répond 200.
# Usage : bash tests/e2e/smoke-site.sh [URL]   (défaut https://www.gitfacet.com)
# Compatible bash 3.2 (macOS) : ni mapfile, ni tableau associatif, ni ${var,,}.
set -euo pipefail

base=${1:-https://www.gitfacet.com}
base=${base%/}
retries=${SMOKE_RETRIES:-30}
pause=${SMOKE_SLEEP:-5}

work=$(mktemp -d "${TMPDIR:-/tmp}/gf-smoke-site.XXXXXX")
trap 'rm -rf "$work"' EXIT

failures=0
ok() { echo "OK     $*"; }
ko() {
  echo "ÉCHEC  $*" >&2
  failures=$((failures + 1))
}

# <url> -> code HTTP (000 si injoignable) ; corps dans $work/body, en-têtes dans $work/headers.
fetch() {
  local c
  : >"$work/body"
  : >"$work/headers"
  c=$(curl -sS --max-time 20 -o "$work/body" -D "$work/headers" -w '%{http_code}' "$1" 2>/dev/null) || true
  echo "${c:-000}"
}

# 1. /healthz, avec réessais (déploiement encore en cours).
code=000
i=1
while [ "$i" -le "$retries" ]; do
  code=$(fetch "$base/healthz")
  [ "$code" = 200 ] && break
  echo "attente de $base/healthz (essai $i/$retries, code $code)"
  i=$((i + 1))
  [ "$i" -le "$retries" ] && sleep "$pause"
done
if [ "$code" != 200 ]; then
  echo "ÉCHEC  $base/healthz : code $code après $retries essais" >&2
  exit 1
fi
ok "/healthz : 200"

# 2. Page d'accueil.
code=$(fetch "$base/")
if [ "$code" = 200 ]; then ok "/ : 200"; else ko "/ : code $code"; fi
cp "$work/body" "$work/index.html"

if grep -qi '^content-security-policy:' "$work/headers"; then
  ok "en-tête Content-Security-Policy présent"
else
  ko "en-tête Content-Security-Policy absent"
fi
if grep -Eqi '^x-frame-options:[[:space:]]*deny[[:space:]]*$' "$work/headers"; then
  ok "en-tête X-Frame-Options: DENY présent"
else
  ko "en-tête X-Frame-Options: DENY absent"
fi
for needle in 'GitFacet' 'Coding agent as company brain'; do
  if grep -Fq "$needle" "$work/index.html"; then
    ok "page : « $needle » présent"
  else
    ko "page : « $needle » absent"
  fi
done

# 3. Fichiers /_astro/ cités par la page.
grep -Eo '(href|src)=["'\'']?/_astro/[^"'\'' >]+' "$work/index.html" |
  sed -E 's/^(href|src)=["'\'']?//' | sort -u >"$work/assets" || true
if [ ! -s "$work/assets" ]; then
  ko "aucun fichier /_astro/ référencé par la page"
fi
while IFS= read -r asset; do
  [ -n "$asset" ] || continue
  code=$(fetch "$base$asset")
  if [ "$code" = 200 ]; then ok "$asset : 200"; else ko "$asset : code $code"; fi
done <"$work/assets"

if [ "$failures" -gt 0 ]; then
  echo "smoke-site : $failures échec(s) sur $base" >&2
  exit 1
fi
echo "smoke-site : tout est OK sur $base"
