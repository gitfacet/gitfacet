#!/usr/bin/env bash
# create-app.sh <staging|production> [--dry-run | --from-file <path>]
#
# Creates the GitHub App for an environment from infra/github-app/manifest.json (read-only, never
# modified), in one action:
#   1. prepares the manifest (production: as-is; staging: "GitFacet Staging",
#      staging.gitfacet.com URLs, private) and adds redirect_url;
#   2. serves a local page (127.0.0.1:8765, never opened automatically) that posts the manifest
#      to GitHub;
#   3. after clicking "Create GitHub App", verifies `state` and exchanges the code;
#   4. saves the raw conversion response (mode 600, outside the repository) BEFORE anything else,
#      so a later failure never loses the one-time credentials;
#   5. writes the six values into the GitHub environment secrets without printing them, writes
#      the public slug as variable GH_APP_SLUG of the "<environment>-plan" environment, then
#      deletes the saved response.
# --dry-run: prints the manifest that would be submitted and exits.
# --from-file <path>: skips the browser flow and writes the six secrets from a conversion
#   response saved by step 4 (resume after a failed secret write; no new click needed).
#
# Environment overrides: GITHUB_APP_REPO (default gitfacet/gitfacet), GITHUB_APP_ORG (default
# gitfacet), GITHUB_APP_NAME (App name; GitHub App names are globally unique),
# GITHUB_APP_SECRETS_ENV (target GitHub environment for the secrets; default: the environment
# argument; for self-tests against a throwaway environment), GITHUB_APP_LISTEN_TIMEOUT (seconds the
# local page waits for the click; default 600).
#
# Requires: curl, jq, python3; outside --dry-run, `gh` authenticated with permission to write
# repository environment secrets.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
manifest_file=$here/manifest.json
repo=${GITHUB_APP_REPO:-gitfacet/gitfacet}
org=${GITHUB_APP_ORG:-gitfacet}
port=8765
listen_timeout=${GITHUB_APP_LISTEN_TIMEOUT:-600}
redirect_url="http://127.0.0.1:$port/created"
usage="usage: create-app.sh <staging|production> [--dry-run | --from-file <path>]"

env_name='' dry_run=0 from_file=''
while (($#)); do
  case $1 in
    staging | production) env_name=$1 ;;
    --dry-run) dry_run=1 ;;
    --from-file) [[ $# -ge 2 && -n $2 ]] || { echo "$usage" >&2; exit 64; }; from_file=$2; shift ;;
    *) echo "$usage" >&2; exit 64 ;;
  esac
  shift
done
[[ -n $env_name ]] || { echo "$usage" >&2; exit 64; }
((dry_run)) && [[ -n $from_file ]] && { echo "$usage" >&2; exit 64; }
for cmd in curl jq python3; do command -v "$cmd" >/dev/null || { echo "create-app: $cmd not found" >&2; exit 2; }; done
[[ $listen_timeout =~ ^[1-9][0-9]*$ ]] || { echo "create-app: GITHUB_APP_LISTEN_TIMEOUT must be a positive number of seconds" >&2; exit 64; }
secrets_env=${GITHUB_APP_SECRETS_ENV:-$env_name}
saved_file=${XDG_STATE_HOME:-$HOME/.local/state}/gitfacet/github-app-$secrets_env.json

# The six fields the secrets are written from; all must be non-empty strings or numbers.
valid_conversion() { # <file>
  jq -e 'all(.id, .slug, .pem, .webhook_secret, .client_id, .client_secret;
    (type == "string" and length > 0) or type == "number")' "$1" >/dev/null 2>&1
}

if [[ -n $from_file ]]; then
  [[ -r $from_file ]] || { echo "create-app: cannot read $from_file" >&2; exit 2; }
  valid_conversion "$from_file" || {
    echo "create-app: $from_file is not a complete conversion response (id, slug, pem, webhook_secret, client_id, client_secret)" >&2
    exit 2
  }
  saved_file=$from_file
else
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
  if [[ -n ${GITHUB_APP_NAME:-} ]]; then
    manifest=$(jq --arg n "$GITHUB_APP_NAME" '.name = $n' <<<"$manifest")
  fi

  if ((dry_run)); then
    printf '%s\n' "$manifest"
    exit 0
  fi
  if [[ -e $saved_file ]]; then
    echo "create-app: a saved conversion response already exists: $saved_file" >&2
    echo "  resume with: $0 $env_name --from-file $saved_file (or delete it if that App is gone)" >&2
    exit 1
  fi
fi

command -v gh >/dev/null || { echo "create-app: gh not found" >&2; exit 2; }
gh auth status >/dev/null 2>&1 || { echo "create-app: gh is not logged in (gh auth login)" >&2; exit 2; }
# Fail before the click, not after: the environment must exist and its secrets must be writable.
gh api "repos/$repo/environments/$secrets_env/secrets/public-key" >/dev/null 2>&1 || {
  echo "create-app: cannot access secrets of environment '$secrets_env' in $repo (missing environment or permission)" >&2
  exit 2
}

if [[ -z $from_file ]]; then
  state=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
  echo "Open http://127.0.0.1:$port/ in your browser, then click 'Create GitHub App'." >&2
  echo "(Automatically shuts down after callback or $listen_timeout seconds.)" >&2

  # The local server only prints the one-time exchange code (valid for one hour).
  code=$(MANIFEST="$manifest" STATE="$state" ORG="$org" PORT="$port" TIMEOUT="$listen_timeout" python3 -I - <<'PY'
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
            elif not q.get("code", [""])[0]:
                result["error"] = "GitHub callback without a code: aborting"
                self.send(400, "missing code: aborted.")
            else:
                result["code"] = q["code"][0]
                self.send(200, "App created: return to your terminal.")
            threading.Thread(target=self.server.shutdown).start()
        else:
            self.send(404, "not found")

try:
    srv = HTTPServer(("127.0.0.1", port), H)
except OSError as e:
    print(f"create-app: cannot listen on 127.0.0.1:{port}: {e}", file=sys.stderr, flush=True)
    os._exit(1)
timeout = int(os.environ["TIMEOUT"])
threading.Timer(timeout, srv.shutdown).start()
srv.serve_forever()
if "code" in result and result["code"]:
    print(result["code"], flush=True)
    os._exit(0)
print("create-app: " + result.get("error", f"no callback from GitHub within {timeout} seconds"), file=sys.stderr, flush=True)
os._exit(1)
PY
  ) || exit 1
  [[ -n $code ]] || { echo "create-app: empty manifest code" >&2; exit 1; }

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
  # The App now exists and its credentials are shown only once: save them before anything else.
  (umask 077 && mkdir -p "$(dirname "$saved_file")" && printf '%s\n' "$conversion" >"$saved_file")
  chmod 600 "$saved_file"
  unset conversion
  echo "Conversion response saved (mode 600): $saved_file" >&2
  valid_conversion "$saved_file" || {
    echo "create-app: conversion response is incomplete; kept in $saved_file for inspection" >&2
    exit 1
  }
fi

set_secret() { # <name> <jq filter>
  jq -ej "$2" "$saved_file" | gh secret set "$1" --env "$secrets_env" --repo "$repo" || {
    echo "create-app: writing secret $1 failed; credentials kept in $saved_file" >&2
    echo "  retry without a new click: $0 $env_name --from-file $saved_file" >&2
    exit 1
  }
}
# GitHub Actions forbids secret names starting with GITHUB_ (HTTP 422), hence the GH_APP_ prefix.
set_secret GH_APP_ID '.id | tostring'
set_secret GH_APP_SLUG '.slug'
set_secret GH_APP_PRIVATE_KEY '.pem'
set_secret GH_APP_WEBHOOK_SECRET '.webhook_secret'
set_secret GH_APP_CLIENT_ID '.client_id'
set_secret GH_APP_CLIENT_SECRET '.client_secret'

app_id=$(jq -r '.id' "$saved_file")
slug=$(jq -r '.slug' "$saved_file")
# The slug is public (github.com/apps/<slug>): the plan environment (infra-ci.yml) reads it as a
# variable, so pull request plans match what the deployment sets.
gh variable set GH_APP_SLUG --env "$secrets_env-plan" --repo "$repo" --body "$slug"
rm -f "$saved_file"
echo "App created: id $app_id, slug $slug"
echo "Secrets written to environment '$secrets_env' of $repo; saved response deleted."
echo "Install the App: https://github.com/apps/$slug/installations/new"
