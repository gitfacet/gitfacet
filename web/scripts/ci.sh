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
# Dummy publishable key: pk_test_ + base64("clerk.example.com$").
NEXT_TELEMETRY_DISABLED=1 \
NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY="pk_test_Y2xlcmsuZXhhbXBsZS5jb20k" \
CLERK_SECRET_KEY="sk_test_ci_dummy" \
  npm run build

test -f .next/standalone/server.js || { echo "FAIL: standalone output missing" >&2; exit 1; }
echo "OK: web/ tested, typechecked, and built"
