#!/usr/bin/env bash
# Mint a short-lived RS256 token for the local OIDC issuer.
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
login=${1:-}
case "$login" in antoine|claire|bob|alice) ;; *) echo "Usage: bash scripts/local-env/token.sh <antoine|claire|bob|alice>" >&2; exit 2 ;; esac
key="$SCRIPT_DIR/.work/oidc/keys/A.pem"
[[ -f "$key" ]] || { echo "OIDC keys are absent. Start with bash scripts/local-env/up.sh --oidc first." >&2; exit 2; }
b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
h=$(printf '{"alg":"RS256","typ":"JWT","kid":"A"}' | b64url)
payload=$(python3 - "$login" <<'PY'
import json, sys, time
login=sys.argv[1]
now=int(time.time())
print(json.dumps({"iss":"https://idp:8443","aud":"gitacl-web","sub":"id-"+login,"iat":now,"exp":now+3600,"email":login+"@acme.test","email_verified":True,"hd":"acme.test"}, separators=(",", ":")))
PY
)
p=$(printf '%s' "$payload" | b64url)
s=$(printf '%s.%s' "$h" "$p" | openssl dgst -sha256 -sign "$key" -binary | b64url)
printf '%s.%s.%s\n' "$h" "$p" "$s"
