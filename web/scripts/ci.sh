#!/usr/bin/env bash
# Point d'entrée CI de web/ (interface I6) : installation, tests, types, construction.
# Aucun secret : la construction utilise des valeurs factices, les tests n'appellent aucun réseau.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

echo "== npm ci"
npm ci --no-audit --no-fund

echo "== npm test"
npm test

echo "== tsc --noEmit"
npx tsc --noEmit

echo "== next build (valeurs factices)"
# Clé publique factice : pk_test_ + base64("clerk.example.com$").
NEXT_TELEMETRY_DISABLED=1 \
NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY="pk_test_Y2xlcmsuZXhhbXBsZS5jb20k" \
CLERK_SECRET_KEY="sk_test_ci_dummy" \
  npm run build

test -f .next/standalone/server.js || { echo "ÉCHEC : sortie standalone absente" >&2; exit 1; }
echo "OK : web/ testé, typé et construit"
