#!/usr/bin/env bash
# create-app.sh <staging|production> [--dry-run]
#
# Creates the GitHub App for an environment from infra/github-app/manifest.json (read-only, never
# modified), in one action:
#   1. prepares the manifest (production: as-is; staging: "GitFacet Staging",
#      staging.gitfacet.com URLs, private) and adds redirect_url;
#   2. opens a local page (127.0.0.1:8765) that posts the manifest to GitHub;
#   3. after clicking "Create GitHub App", verifies `state` and exchanges the code;
#   4. writes the six values into the GitHub environment secrets without printing them.
# --dry-run: prints the manifest that would be submitted and exits.
#
# Requires: curl, jq, python3; outside --dry-run, `gh` authenticated with permission to write
# repository environment secrets.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
manifest_file=$here/manifest.json
repo=${GITHUB_APP_REPO:-gitfacet/gitfacet}
org=${GITHUB_APP_ORG:-gitfacet}
port=8765
redirect_url="http://127.0.0.1:$port/created"

env_name='' dry_run=0
for arg in "$@"; do
  case $arg in
    staging | production) env_name=$arg ;;
    --dry-run) dry_run=1 ;;
    *) echo "usage: create-app.sh <staging|production> [--dry-run]" >&2; exit 64 ;;
  esac
done
[[ -n $env_name ]] || { echo "usage: create-app.sh <staging|production> [--dry-run]" >&2; exit 64; }
for cmd in curl jq python3; do command -v "$cmd" >/dev/null || { echo "create-app: $cmd not found" >&2; exit 2; }; done

if [[ $env_name == staging ]]; then
  manifest=$(jq --arg r "$redirect_url" '
    def stg: sub("^https://gitfacet\\.com"; "https://staging.gitfacet.com");
    .name = "GitFacet Staging"
    | .url |= stg
    | .hook_attributes.url |= stg
    | .callback_urls |= map(stg)
    | .setup_url |= stg
    | .public = false
    | .redirect_url = $r' "$manifest_file")
else
  manifest=$(jq --arg r "$redirect_url" '.redirect_url = $r' "$manifest_file")
fi

if ((dry_run)); then
  printf '%s\n' "$manifest"
  exit 0
fi

command -v gh >/dev/null || { echo "create-app: gh not found" >&2; exit 2; }
gh auth status >/dev/null 2>&1 || { echo "create-app: gh is not logged in (gh auth login)" >&2; exit 2; }

state=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
echo "Open http://127.0.0.1:$port/ in your browser, then click 'Create GitHub App'." >&2
echo "(Automatically shuts down after callback or 10 minutes.)" >&2

# The local server only prints the one-time exchange code (valid for one hour).
code=$(MANIFEST="$manifest" STATE="$state" ORG="$org" PORT="$port" python3 -I - <<'PY'
import html, json, os, sys, threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit

manifest, state, org, port = os.environ["MANIFEST"], os.environ["STATE"], os.environ["ORG"], int(os.environ["PORT"])
result = {}

class H(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send(self, status, body):
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        u = urlsplit(self.path)
        if u.path == "/":
            action = f"https://github.com/organizations/{org}/settings/apps/new?state={state}"
            self.send(200, f"""<!doctype html><meta charset="utf-8"><title>GitFacet</title>
<form id="f" method="post" action="{html.escape(action)}">
<input type="hidden" name="manifest" value="{html.escape(manifest)}">
<button type="submit">Submit manifest to GitHub</button></form>
<script>document.getElementById('f').submit()</script>""")
        elif u.path == "/created":
            q = parse_qs(u.query)
            if q.get("state", [""])[0] != state:
                result["error"] = "state mismatch: aborting without exchange"
                self.send(400, "invalid state: aborted.")
            else:
                result["code"] = q.get("code", [""])[0]
                self.send(200, "App created: return to your terminal.")
            threading.Thread(target=self.server.shutdown).start()
        else:
            self.send(404, "not found")

srv = HTTPServer(("127.0.0.1", port), H)
threading.Timer(600, srv.shutdown).start()
srv.serve_forever()
if "code" in result and result["code"]:
    print(result["code"], flush=True)
    os._exit(0)
print("create-app: " + result.get("error", "no callback from GitHub within 10 minutes"), file=sys.stderr, flush=True)
os._exit(1)
PY
)
[[ -n $code ]] || { echo "create-app: empty manifest code" >&2; exit 1; }

# The exchange response stays in memory: never written to disk or printed.
# POST /app-manifests/{code}/conversions is unauthenticated per GitHub REST API docs.
resp=$(curl -sS -X POST \
  -H "Accept: application/vnd.github+json" \
  -H "X-GitHub-Api-Version: 2022-11-28" \
  -w '\n%{http_code}' \
  "https://api.github.com/app-manifests/$code/conversions")
http_code=${resp##*$'\n'}
conversion=${resp%$'\n'*}
unset resp code
if [[ $http_code != 201 ]]; then
  err_msg=$(jq -r '.message // empty' <<<"$conversion" 2>/dev/null || true)
  unset conversion
  echo "create-app: manifest conversion failed (HTTP $http_code${err_msg:+: $err_msg})" >&2
  exit 1
fi
set_secret() { # <name> <jq filter>
  jq -r "$2" <<<"$conversion" | gh secret set "$1" --env "$env_name" --repo "$repo"
}
# GitHub Actions forbids secret names starting with GITHUB_ (HTTP 422), hence the GH_APP_ prefix.
set_secret GH_APP_ID '.id | tostring'
set_secret GH_APP_SLUG '.slug'
set_secret GH_APP_PRIVATE_KEY '.pem'
set_secret GH_APP_WEBHOOK_SECRET '.webhook_secret'
set_secret GH_APP_CLIENT_ID '.client_id'
set_secret GH_APP_CLIENT_SECRET '.client_secret'

app_id=$(jq -r '.id' <<<"$conversion")
slug=$(jq -r '.slug' <<<"$conversion")
unset conversion
echo "App created: id $app_id, slug $slug"
echo "Secrets written to environment '$env_name' of $repo."
echo "Install the App: https://github.com/apps/$slug/installations/new"
