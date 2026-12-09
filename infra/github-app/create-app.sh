#!/usr/bin/env bash
# create-app.sh <staging|production> [--dry-run]
#
# Crée l'App GitHub d'un environnement depuis infra/github-app/manifest.json (lu, jamais
# modifié), en une action :
#   1. prépare le manifeste (production : tel quel ; staging : « GitFacet Staging »,
#      adresses en staging.gitfacet.com, privée) et ajoute redirect_url ;
#   2. ouvre une page locale (127.0.0.1:8765) qui envoie le manifeste à GitHub ;
#   3. après le clic sur « Create GitHub App », vérifie `state` et échange le code ;
#   4. écrit les cinq valeurs dans les secrets de l'environnement GitHub, sans les afficher.
# --dry-run : affiche le manifeste qui serait envoyé, et s'arrête.
#
# Exige : jq, python3 ; hors --dry-run, gh connecté avec le droit d'écrire les secrets
# d'environnement du dépôt.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
manifest_file=$here/manifest.json
repo=${GITHUB_APP_REPO:-eltonio450/git-acl}
org=${GITHUB_APP_ORG:-gitfacet}
port=8765
redirect_url="http://127.0.0.1:$port/created"

env_name='' dry_run=0
for arg in "$@"; do
  case $arg in
    staging | production) env_name=$arg ;;
    --dry-run) dry_run=1 ;;
    *) echo "usage : create-app.sh <staging|production> [--dry-run]" >&2; exit 64 ;;
  esac
done
[[ -n $env_name ]] || { echo "usage : create-app.sh <staging|production> [--dry-run]" >&2; exit 64; }
for cmd in jq python3; do command -v "$cmd" >/dev/null || { echo "create-app : $cmd introuvable" >&2; exit 2; }; done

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

command -v gh >/dev/null || { echo "create-app : gh introuvable" >&2; exit 2; }
gh auth status >/dev/null 2>&1 || { echo "create-app : gh n'est pas connecté (gh auth login)" >&2; exit 2; }

state=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
echo "Ouvrir http://127.0.0.1:$port/ dans le navigateur, puis cliquer sur « Create GitHub App »." >&2
echo "(Arrêt automatique après un retour ou 10 minutes.)" >&2

# Le serveur local n'affiche que le code d'échange, à usage unique et valable une heure.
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
<button type="submit">Envoyer le manifeste à GitHub</button></form>
<script>document.getElementById('f').submit()</script>""")
        elif u.path == "/created":
            q = parse_qs(u.query)
            if q.get("state", [""])[0] != state:
                result["error"] = "state différent : abandon sans échange"
                self.send(400, "state invalide : abandon.")
            else:
                result["code"] = q.get("code", [""])[0]
                self.send(200, "App créée : retourner au terminal.")
            threading.Thread(target=self.server.shutdown).start()
        else:
            self.send(404, "introuvable")

srv = HTTPServer(("127.0.0.1", port), H)
threading.Timer(600, srv.shutdown).start()
srv.serve_forever()
if "code" in result and result["code"]:
    print(result["code"])
    os._exit(0)
print("create-app : " + result.get("error", "aucun retour de GitHub en 10 minutes"), file=sys.stderr)
os._exit(1)
PY
)

# La réponse de l'échange reste en mémoire : jamais écrite sur disque ni affichée.
conversion=$(gh api -X POST "/app-manifests/$code/conversions")
unset code
set_secret() { # <nom> <filtre jq>
  jq -r "$2" <<<"$conversion" | gh secret set "$1" --env "$env_name" --repo "$repo"
}
set_secret GITHUB_APP_ID '.id | tostring'
set_secret GITHUB_APP_PRIVATE_KEY '.pem'
set_secret GITHUB_APP_WEBHOOK_SECRET '.webhook_secret'
set_secret GITHUB_APP_CLIENT_ID '.client_id'
set_secret GITHUB_APP_CLIENT_SECRET '.client_secret'

app_id=$(jq -r '.id' <<<"$conversion")
slug=$(jq -r '.slug' <<<"$conversion")
unset conversion
echo "App créée : identifiant $app_id, nom court $slug"
echo "Secrets écrits dans l'environnement « $env_name » de $repo."
echo "Installer l'App : https://github.com/apps/$slug/installations/new"
