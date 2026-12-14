#!/usr/bin/env bash
# CI entry point for web/ (interface I6): install, test, typecheck, build.
# No secrets: build uses dummy values, tests make no network calls.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

echo "== npm ci"
npm ci --no-audit --no-fund

echo "== npm test"
npm test

echo "== tsc --noEmit"
npx tsc --noEmit

echo "== next build (dummy values)"
# Nothing connects during the build: auth (lib/server/auth.ts) is created on first request.
NEXT_TELEMETRY_DISABLED=1 \
BETTER_AUTH_SECRET="ci-dummy-ci-dummy-ci-dummy-ci-dummy" \
BETTER_AUTH_URL="https://app.example.test" \
  npm run build

test -f .next/standalone/server.js || { echo "FAIL: standalone output missing" >&2; exit 1; }
echo "OK: web/ tested, typechecked, and built"
