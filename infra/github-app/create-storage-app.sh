#!/usr/bin/env bash
# create-storage-app.sh <staging|production> [options]
#
# Creates the private GitHub App used by managed GitHub storage, writes its credentials to the
# selected GitHub Environment, and optionally synchronizes its installation ID. Credentials are
# saved with mode 600 before any GitHub write so a failed write can be retried with --from-file.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
manifest_file=$here/storage-manifest.json
repo=${GITHUB_STORAGE_APP_REPO:-gitfacet/gitfacet}
port=${GITHUB_STORAGE_APP_PORT:-8765}
listen_timeout=${GITHUB_STORAGE_LISTEN_TIMEOUT:-600}
org_override=${GITHUB_STORAGE_APP_ORG:-}
app_name_override=${GITHUB_STORAGE_APP_NAME:-}
secrets_env_override=${GITHUB_STORAGE_SECRETS_ENV:-}
usage="usage: create-storage-app.sh <staging|production> [--org <storage-org>] [--app-slug <slug>] [--port <port>] [--dry-run | --from-file <path> | --sync-installation]"

env_name=''
app_slug=''
dry_run=0
from_file=''
sync_installation=0
org=''
app_name=''
app_url=''
secrets_env=''

while (($#)); do
  case $1 in
    staging|production)
      [[ -z $env_name ]] || { echo "$usage" >&2; exit 64; }
      env_name=$1
      ;;
    --org)
      [[ $# -ge 2 && -n ${2:-} ]] || { echo "$usage" >&2; exit 64; }
      org_override=$2
      shift
      ;;
    --app-slug)
      [[ $# -ge 2 && -n ${2:-} ]] || { echo "$usage" >&2; exit 64; }
      app_slug=$2
      shift
      ;;
    --port)
      [[ $# -ge 2 && -n ${2:-} ]] || { echo "$usage" >&2; exit 64; }
      port=$2
      shift
      ;;
    --dry-run) dry_run=1 ;;
    --from-file)
      [[ $# -ge 2 && -n ${2:-} ]] || { echo "$usage" >&2; exit 64; }
      from_file=$2
      shift
      ;;
    --sync-installation) sync_installation=1 ;;
    *) echo "$usage" >&2; exit 64 ;;
  esac
  shift
done
[[ -n $env_name ]] || { echo "$usage" >&2; exit 64; }
mode_count=$dry_run
[[ -n $from_file ]] && mode_count=$((mode_count + 1))
((sync_installation)) && mode_count=$((mode_count + 1))
((mode_count > 1)) && { echo "$usage" >&2; exit 64; }
[[ $port =~ ^[0-9]+$ && $port -ge 1 && $port -le 65535 ]] || {
  echo "create-storage-app: port must be an integer from 1 to 65535" >&2
  exit 64
}
[[ $listen_timeout =~ ^[1-9][0-9]*$ ]] || {
  echo "create-storage-app: GITHUB_STORAGE_LISTEN_TIMEOUT must be a positive number of seconds" >&2
  exit 64
}

if [[ $env_name == staging ]]; then
  org=${org_override:-gitfacet-repos-staging}
  app_name=${app_name_override:-gitfacet-storage-staging}
  app_url=https://staging.gitfacet.com
  secrets_env=${secrets_env_override:-staging}
else
  org=${org_override:-gitfacet-repos}
  app_name=${app_name_override:-gitfacet-storage}
  app_url=https://gitfacet.com
  secrets_env=${secrets_env_override:-production}
fi
redirect_url="http://127.0.0.1:$port/created"
saved_file=${XDG_STATE_HOME:-$HOME/.local/state}/gitfacet/github-storage-app-$secrets_env.json

command -v jq >/dev/null 2>&1 || { echo "create-storage-app: jq not found" >&2; exit 2; }
valid_conversion() {
  jq -e 'all(.id, .slug, .pem; (type == "string" and length > 0) or type == "number")' "$1" >/dev/null 2>&1
}

if [[ -n $from_file ]]; then
  [[ -r $from_file ]] || { echo "create-storage-app: cannot read $from_file" >&2; exit 2; }
  valid_conversion "$from_file" || {
    echo "create-storage-app: $from_file is not a complete conversion response (id, slug, pem)" >&2
    exit 2
  }
  saved_file=$from_file
fi

manifest=$(jq --arg r "$redirect_url" --arg n "$app_name" --arg u "$app_url" \
  '.redirect_url = $r | .name = $n | .url = $u | .hook_attributes.url = ($u + "/api/health")' \
  "$manifest_file")
if [[ -n $app_name_override ]]; then
  manifest=$(jq --arg n "$app_name_override" '.name = $n' <<<"$manifest")
fi
if ((dry_run)); then
  printf '%s\n' "$manifest"
  exit 0
fi

if [[ -z $from_file && $sync_installation == 0 && -e $saved_file ]]; then
  echo "create-storage-app: a saved conversion response already exists: $saved_file" >&2
  echo "  resume with: $0 $env_name --from-file $saved_file (or delete it if that App is gone)" >&2
  exit 1
fi
for cmd in curl python3 gh; do
  command -v "$cmd" >/dev/null 2>&1 || { echo "create-storage-app: $cmd not found" >&2; exit 2; }
done
gh auth status >/dev/null 2>&1 || { echo "create-storage-app: gh is not logged in (gh auth login)" >&2; exit 2; }
gh api "repos/$repo/environments/$secrets_env/secrets/public-key" >/dev/null 2>&1 || {
  echo "create-storage-app: cannot access secrets of environment '$secrets_env' in $repo (missing environment or permission)" >&2
  exit 2
}
if [[ -z $from_file || $sync_installation == 1 ]]; then
  if ! gh api "orgs/$org" >/dev/null 2>&1; then
    echo "create-storage-app: GitHub organization '$org' does not exist or is inaccessible." >&2
    echo "Create it first at https://github.com/organizations/plan, then retry." >&2
    exit 2
  fi
fi

set_variable() {
  local name=$1 value=$2
  gh variable set "$name" --body "$value" --env "$secrets_env" --repo "$repo" || {
    echo "create-storage-app: writing variable $name failed" >&2
    if [[ -n $saved_file && -e $saved_file ]]; then
      echo "  retry with: $0 $env_name --from-file $saved_file" >&2
    fi
    exit 1
  }
}

if ((sync_installation)); then
  installations=$(gh api "orgs/$org/installations") || {
    echo "create-storage-app: could not list installations for '$org'" >&2
    exit 2
  }
  target_slug=$app_slug
  if [[ -z $target_slug ]]; then
    target_slug=$(gh variable get GH_STORAGE_APP_SLUG --env "$secrets_env" --repo "$repo" 2>/dev/null || true)
  fi
  if [[ -n $target_slug ]]; then
    selected=$(jq -c --arg slug "$target_slug" '[.installations[]? | select(.app_slug == $slug)] | if length == 1 then .[0] else empty end' <<<"$installations")
    [[ -n $selected ]] || {
      echo "create-storage-app: App '$target_slug' is not installed on '$org' or could not be found." >&2
      echo "Install it at https://github.com/apps/$target_slug/installations/new" >&2
      exit 2
    }
    if ! jq -e '.permissions.administration == "write" and .permissions.contents == "write"' <<<"$selected" >/dev/null; then
      echo "create-storage-app: installation '$target_slug' lacks administration=write and contents=write permissions." >&2
      echo "Update or install it at https://github.com/apps/$target_slug/installations/new" >&2
      exit 2
    fi
  else
    candidates=$(jq -c '[.installations[]? | select(.permissions.administration == "write" and .permissions.contents == "write")]' <<<"$installations")
    count=$(jq 'length' <<<"$candidates")
    if [[ $count != 1 ]]; then
      available=$(jq -r '[.installations[]?.app_slug // empty] | join(", ")' <<<"$installations")
      echo "create-storage-app: could not choose one storage installation on '$org' (found $count with required permissions)." >&2
      echo "Available app slugs: ${available:-none}" >&2
      echo "Retry with --app-slug <slug> after installing at https://github.com/apps/<slug>/installations/new" >&2
      exit 2
    fi
    selected=$(jq -c '.[0]' <<<"$candidates")
    target_slug=$(jq -r '.app_slug' <<<"$selected")
  fi
  installation_id=$(jq -r '.id // empty' <<<"$selected")
  [[ $installation_id =~ ^[1-9][0-9]*$ ]] || {
    echo "create-storage-app: selected installation has no positive numeric id" >&2
    exit 2
  }
  set_variable GH_STORAGE_MODE github
  set_variable GH_STORAGE_ORG "$org"
  set_variable GH_STORAGE_INSTALLATION_ID "$installation_id"
  echo "Storage installation synchronized: id $installation_id, org $org"
  exit 0
fi

if [[ -z $from_file && $sync_installation == 0 ]]; then
  state=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
  echo "Open http://127.0.0.1:$port/ in your browser, then create the GitHub App." >&2
  echo "(Automatically shuts down after callback or $listen_timeout seconds.)" >&2
  code=$(MANIFEST="$manifest" STATE="$state" ORG="$org" PORT="$port" TIMEOUT="$listen_timeout" python3 -I - <<'PY'
import html
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit

manifest, state, org = os.environ["MANIFEST"], os.environ["STATE"], os.environ["ORG"]
port, timeout = int(os.environ["PORT"]), int(os.environ["TIMEOUT"])
result = {}

class Handler(BaseHTTPRequestHandler):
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
        url = urlsplit(self.path)
        if url.path == "/":
            action = f"https://github.com/organizations/{org}/settings/apps/new?state={state}"
            self.send(200, f'''<!doctype html><meta charset="utf-8"><title>GitFacet storage</title>
<form method="post" action="{html.escape(action)}"><input type="hidden" name="manifest" value="{html.escape(manifest)}"><button type="submit">Create GitHub App</button></form>
<script>document.forms[0].submit()</script>''')
        elif url.path == "/created":
            query = parse_qs(url.query)
            if query.get("state", [""])[0] != state:
                result["error"] = "state mismatch: aborting without exchange"
                self.send(400, "invalid state: aborted")
            elif not query.get("code", [""])[0]:
                result["error"] = "GitHub callback without a code: aborting"
                self.send(400, "missing code: aborted")
            else:
                result["code"] = query["code"][0]
                self.send(200, "App created: return to your terminal")
            threading.Thread(target=self.server.shutdown).start()
        else:
            self.send(404, "not found")

try:
    server = HTTPServer(("127.0.0.1", port), Handler)
except OSError as error:
    print(f"create-storage-app: cannot listen on 127.0.0.1:{port}: {error}", file=sys.stderr, flush=True)
    os._exit(1)
threading.Timer(timeout, server.shutdown).start()
server.serve_forever()
if result.get("code"):
    print(result["code"], flush=True)
    os._exit(0)
print("create-storage-app: " + result.get("error", f"no callback from GitHub within {timeout} seconds"), file=sys.stderr, flush=True)
os._exit(1)
PY
  ) || exit 1
  [[ -n $code ]] || { echo "create-storage-app: empty manifest code" >&2; exit 1; }
  response=$(curl -sS -X POST -H 'Accept: application/vnd.github+json' \
    -H 'X-GitHub-Api-Version: 2022-11-28' -w '\n%{http_code}' \
    "https://api.github.com/app-manifests/$code/conversions")
  http_code=${response##*$'\n'}
  conversion=${response%$'\n'*}
  unset response code
  if [[ $http_code != 201 ]]; then
    message=$(jq -r '.message // empty' <<<"$conversion" 2>/dev/null || true)
    echo "create-storage-app: manifest conversion failed (HTTP $http_code${message:+: $message})" >&2
    exit 1
  fi
  (umask 077 && mkdir -p "$(dirname "$saved_file")" && printf '%s\n' "$conversion" >"$saved_file")
  chmod 600 "$saved_file"
  unset conversion
  echo "Conversion response saved (mode 600): $saved_file" >&2
  valid_conversion "$saved_file" || {
    echo "create-storage-app: conversion response is incomplete; kept in $saved_file for inspection" >&2
    echo "  retry with: $0 $env_name --from-file $saved_file" >&2
    exit 1
  }
fi

set_secret() {
  local name=$1 filter=$2
  jq -ej "$filter" "$saved_file" | gh secret set "$name" --env "$secrets_env" --repo "$repo" || {
    echo "create-storage-app: writing $name failed; credentials kept in $saved_file" >&2
    echo "  retry with: $0 $env_name --from-file $saved_file" >&2
    exit 1
  }
}
set_secret GH_STORAGE_APP_ID '.id | tostring'
set_secret GH_STORAGE_APP_PRIVATE_KEY '.pem'
set_variable GH_STORAGE_APP_SLUG "$(jq -r '.slug | tostring' "$saved_file")"
app_id=$(jq -r '.id | tostring' "$saved_file")
slug=$(jq -r '.slug | tostring' "$saved_file")
rm -f "$saved_file"
echo "Storage App created: id $app_id, slug $slug"
echo "Credentials written to environment '$secrets_env' of $repo; saved response deleted."
echo "Install the App on $org: https://github.com/apps/$slug/installations/new"
echo "Next: bash infra/github-app/create-storage-app.sh $env_name --org $org --sync-installation"
