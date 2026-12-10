#!/usr/bin/env bash
# Simulates the identity provider and runs all test cases against the reference verifier.
# Usage: tests/idp/run.sh   (non-zero exit code if any case fails)
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORK="$DIR/.work"
PROJECT=gitacl-idp
COMPOSE=(docker compose -p "$PROJECT" -f "$DIR/compose.yaml")

for bin in docker node npm openssl git curl; do
  command -v "$bin" >/dev/null || { echo "missing prerequisite: $bin" >&2; exit 2; }
done

cleanup() {
  "${COMPOSE[@]}" down -v --remove-orphans >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT
cleanup
mkdir -p "$WORK/tls"

# Test certificate for localhost: mock provider is served over HTTPS, just like Google.
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=localhost" \
  -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" \
  -keyout "$WORK/tls/key.pem" -out "$WORK/tls/cert.pem" 2>/dev/null
openssl pkcs12 -export -name idp -in "$WORK/tls/cert.pem" -inkey "$WORK/tls/key.pem" \
  -out "$WORK/tls/idp.p12" -passout pass:changeit
chmod 644 "$WORK/tls/"*

# Pinned dependency (jose) installed locally from package-lock.json.
(cd "$DIR" && npm ci --ignore-scripts --no-audit --no-fund --silent)

"${COMPOSE[@]}" up -d --quiet-pull >/dev/null 2>&1 || "${COMPOSE[@]}" up -d
PORT="$("${COMPOSE[@]}" port mock-idp 8080 | awk -F: '{print $NF}')"
MOCK_BASE="https://localhost:$PORT"
for _ in $(seq 1 120); do
  curl -sf --cacert "$WORK/tls/cert.pem" "$MOCK_BASE/isalive" >/dev/null && break
  sleep 0.5
done
curl -sf --cacert "$WORK/tls/cert.pem" "$MOCK_BASE/isalive" >/dev/null \
  || { echo "mock provider is not responding" >&2; "${COMPOSE[@]}" logs >&2; exit 2; }

set +e
MOCK_BASE="$MOCK_BASE" WORK="$WORK" NODE_EXTRA_CA_CERTS="$WORK/tls/cert.pem" \
  node "$DIR/cases.mjs"
status=$?
set -e
echo "exit code: $status"
exit "$status"
