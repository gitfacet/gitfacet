#!/usr/bin/env bash
# Vérification complète de la landing : installation figée, typage Astro, build statique.
# Usage : bash site/scripts/ci.sh (depuis n'importe quel dossier).
set -euo pipefail

SITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$SITE_DIR"

export ASTRO_TELEMETRY_DISABLED=1

echo "==> npm ci"
npm ci --no-audit --no-fund

echo "==> design tokens"
node scripts/tokens.mjs --check

echo "==> astro check"
npx --no-install astro check

echo "==> astro build"
npm run build

INDEX="dist/index.html"
echo "==> vérification de $INDEX"
if [[ ! -s "$INDEX" ]]; then
  echo "ERREUR : $INDEX absent ou vide" >&2
  exit 1
fi
if ! head -c 64 "$INDEX" | grep -qi '^<!doctype html>'; then
  echo "ERREUR : $INDEX ne commence pas par <!DOCTYPE html>" >&2
  exit 1
fi
if ! grep -q 'GitFacet' "$INDEX"; then
  echo "ERREUR : $INDEX ne contient pas « GitFacet »" >&2
  exit 1
fi
if grep -qiE '<script[^>]*>[^<]+</script>|style="' "$INDEX"; then
  echo "ERREUR : script ou style en ligne détecté (bloqué par la CSP de nginx.conf)" >&2
  exit 1
fi

# Files served by Cloudflare Pages: response headers (public/_headers) and health check.
echo "==> checking dist/_headers and dist/healthz (Cloudflare Pages)"
for f in dist/_headers dist/healthz; do
  if [[ ! -s "$f" ]]; then
    echo "ERROR: $f missing or empty" >&2
    exit 1
  fi
done
if ! grep -q 'Content-Security-Policy: ' dist/_headers; then
  echo "ERROR: dist/_headers does not set Content-Security-Policy" >&2
  exit 1
fi
if ! grep -q 'X-Frame-Options: DENY' dist/_headers; then
  echo "ERROR: dist/_headers does not set X-Frame-Options: DENY" >&2
  exit 1
fi
if [[ "$(cat dist/healthz)" != ok ]]; then
  echo "ERROR: dist/healthz must contain ok" >&2
  exit 1
fi

echo "OK : site construit dans $SITE_DIR/dist"
