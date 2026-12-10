#!/usr/bin/env bash
# Essai à blanc de l'infrastructure : exécute pour de vrai les scripts et le module dns contre
# les faux services de mock-apis.py, sans aucun secret ni accès aux vrais comptes.
#
# Dépendances : python3, jq, curl, tofu (ou TOFU=<chemin>).
# Étapes 1 à 6 : voir docs/design/opus-infra-package.md §9.
# Étape 6 : modules dns et site-edge contre le faux Cloudflare (création, plan vide, mise à jour,
# suppression, refus avant tout appel).
# Étape 8 : validité des racines (dont envs/site) et domaines par défaut.
# Étape 9 : tests/e2e/smoke-site.sh contre une fausse landing Python locale (cas passant et refus,
# redirection www).
# Step 10: Cloudflare invariants of the workflows and scripts (no GoDaddy left).
# Step 11: migration of the envs/site state from Railway to Cloudflare Pages: the Railway project
# is forgotten (removed { destroy = false }), the landing service and custom domain are destroyed,
# the Pages project and domain are created and the apex CNAME moves to <project>.pages.dev.
# Étape 7 (migrations Postgres) : déléguée à web/scripts/test-migrations.sh, propriété du lot
# web (web/db/migrate.mjs, embarqué dans l'image web/Dockerfile). Lancée si le script existe et
# que DRY_RUN_SKIP_DOCKER ne vaut pas 1 ; sinon sautée avec une annonce.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
tofu_bin=${TOFU:-tofu}
work=$(mktemp -d "${TMPDIR:-/tmp}/gf-dry-run.XXXXXX")
mock_pid=''

cleanup() {
  if [[ -n $mock_pid ]]; then kill "$mock_pid" 2>/dev/null || true; wait "$mock_pid" 2>/dev/null || true; fi
  if [[ ${KEEP:-0} != 1 ]]; then rm -rf "$work"; else echo "dossier conservé : $work"; fi
}
trap cleanup EXIT

for cmd in python3 jq curl "$tofu_bin"; do
  command -v "$cmd" >/dev/null || { echo "dry-run : $cmd introuvable" >&2; exit 2; }
done

# Les scripts ne doivent ni masquer ni écrire dans $GITHUB_ENV pendant l'essai.
unset GITHUB_ACTIONS GITHUB_ENV
export TF_IN_AUTOMATION=1 TF_INPUT=0
# One provider download per run (cloudflare/cloudflare weighs ~100 MB), shared by every init.
export TF_PLUGIN_CACHE_DIR=${TF_PLUGIN_CACHE_DIR:-$work/plugin-cache}
mkdir -p "$TF_PLUGIN_CACHE_DIR"
# Never let a real GoDaddy or Cloudflare credential reach the dry run.
unset GODADDY_API_TOKEN TF_VAR_godaddy_api_token CLOUDFLARE_API_TOKEN TF_VAR_cloudflare_api_token \
  CLOUDFLARE_ZONE_ID TF_VAR_cloudflare_zone_id CLOUDFLARE_ACCOUNT_ID TF_VAR_cloudflare_account_id

# Fake identifiers of step 11: zone gitfacet.com and Pages account. Step 6 uses the default zone
# of the dns-fixture root (dryrun.test).
site_zone_id=fedcba9876543210fedcba9876543210
cf_account_id=00112233445566778899aabbccddeeff
MOCK_CLOUDFLARE_ZONES=$site_zone_id=gitfacet.com python3 "$root/infra/tests/mock-apis.py" serve "$work/mock" "$work/ready.json" &
mock_pid=$!
for _ in $(seq 1 50); do [[ -s $work/ready.json ]] && break; sleep 0.1; done
[[ -s $work/ready.json ]] || { echo "dry-run : les faux services n'ont pas démarré" >&2; exit 2; }
calls=$work/mock/calls.jsonl

export RAILWAY_API_TOKEN=dry-run RAILWAY_WORKSPACE_ID=ws-dry-run
RAILWAY_GRAPHQL_ENDPOINT=$(jq -r .railway "$work/ready.json")
CLOUDFLARE_API_URL=$(jq -r .cloudflare "$work/ready.json")
CLERK_API_URL=$(jq -r .clerk "$work/ready.json")
EGRESS_PROXY=$(jq -r .egress "$work/ready.json")
export RAILWAY_GRAPHQL_ENDPOINT CLERK_API_URL
# Dummy Cloudflare token: the provider only accepts [A-Za-z0-9_-] (40 characters for a real one).
cf_token=dry-run-token-0000000000000000000000000000

passed=0 failed=0
ok() { echo "OK     $*"; passed=$((passed + 1)); }
ko() { echo "ÉCHEC  $*"; failed=$((failed + 1)); }
check() { # <libellé> <commande…> : OK si la commande réussit
  local label=$1
  shift
  if "$@"; then ok "$label"; else ko "$label"; fi
}
ncalls() { wc -l <"$calls" | tr -d ' '; }
since() { tail -n +"$(($1 + 1))" "$calls"; } # appels notés après la ligne <n>
count_since() { # <n> <filtre jq>
  since "$1" | jq -s "[.[] | select($2)] | length"
}

tfstate=$root/infra/bootstrap/create-tfstate-db.sh
pg_re='^PG_CONN_STR=postgres://tfstate:[0-9a-f]{48}@tfstate\.proxy\.rlwy\.test:54321/tfstate\?sslmode=require$'

# ---------------------------------------------------------------- 1. base absente
echo "== 1. create-tfstate-db.sh --print-only sur un espace vide"
rc=0
out=$("$tfstate" --print-only 2>&1) || rc=$?
check "code 3 sur base absente (rc=$rc)" test "$rc" = 3
check "message « base d'état absente »" grep -q "base d'état absente : lancer le script sans --print-only" <<<"$out"
check "aucune mutation en --print-only" test "$(count_since 0 '.kind == "mutation"')" = 0

# ---------------------------------------------------------------- 2. création
echo "== 2. create-tfstate-db.sh --print (création)"
n=$(ncalls)
first=$(TFSTATE_SKIP_WAIT=1 "$tfstate" --print 2>"$work/step2.err") || { cat "$work/step2.err" >&2; first=''; }
check "adresse de la forme attendue" grep -Eq "$pg_re" <<<"$first"
for op in ProjectCreate ServiceCreate VolumeCreate TcpProxyCreate ServiceInstanceDeployV2; do
  check "mutation $op envoyée" test "$(count_since "$n" ".operation == \"$op\"")" = 1
done

# ---------------------------------------------------------------- 3. idempotence
echo "== 3. seconde exécution"
n=$(ncalls)
second=$(TFSTATE_SKIP_WAIT=1 "$tfstate" --print 2>/dev/null) || second=''
check "aucune mutation à la seconde exécution" test "$(count_since "$n" '.kind == "mutation"')" = 0
check "adresse identique" test "$first" = "$second"
third=$("$tfstate" --print-only --print 2>/dev/null) || third=''
check "--print-only rend la même adresse" test "$first" = "$third"

# ---------------------------------------------------------------- 4. identifiants par nom
echo "== 4. railway-ids.sh"
ids=$("$root/infra/scripts/railway-ids.sh" gitfacet-tfstate production postgres 2>&1) || ids=''
check "trois identifiants" test "$(grep -Ec '^RAILWAY_(PROJECT|ENVIRONMENT|SERVICE)_ID=[0-9a-f-]{36}$' <<<"$ids")" = 3
rc=0
"$root/infra/scripts/railway-ids.sh" gitfacet-tfstate production inconnu >/dev/null 2>&1 || rc=$?
check "nom inconnu : code 4 (rc=$rc)" test "$rc" = 4

# ---------------------------------------------------------------- 5. client OAuth Clerk
echo "== 5. clerk-oauth-app-ensure.sh"
ensure=$root/infra/scripts/clerk-oauth-app-ensure.sh
export CLERK_API_KEY=dry-run REDIRECT_URI=http://127.0.0.1/callback
n=$(ncalls)
check "première exécution réussie" env OAUTH_APPLICATION_ID=oa_dryrun "$ensure"
check "un PATCH la première fois" test "$(count_since "$n" '.method == "PATCH"')" = 1
n=$(ncalls)
check "seconde exécution réussie" env OAUTH_APPLICATION_ID=oa_dryrun "$ensure"
check "aucun PATCH la seconde fois" test "$(count_since "$n" '.method == "PATCH"')" = 0
touch "$work/mock/clerk_ignore_pkce"
rc=0
OAUTH_APPLICATION_ID=oa_dryrun_ignore "$ensure" 2>/dev/null || rc=$?
rm -f "$work/mock/clerk_ignore_pkce"
check "PKCE ignoré par Clerk détecté : code 1 (rc=$rc)" test "$rc" = 1
rc=0
OAUTH_APPLICATION_ID=oa_dryrun_private "$ensure" 2>/dev/null || rc=$?
check "client non public détecté : code 1 (rc=$rc)" test "$rc" = 1

# ---------------------------------------------------------------- 6. module dns
echo "== 6. modules dns et site-edge contre le faux Cloudflare"
fx=$work/dns-fixture
mkdir -p "$fx"
sed "s#\"../../modules/#\"$root/infra/modules/#" "$root/infra/tests/dns-fixture/main.tf" >"$fx/main.tf"
cp "$root/infra/tests/dns-fixture/.terraform.lock.hcl" "$fx/"
export TF_VAR_cloudflare_api_url=$CLOUDFLARE_API_URL
tf() { "$tofu_bin" -chdir="$fx" "$@" -no-color >>"$work/tofu.log" 2>&1; }
cf_count() { # <n> <méthode> <suffixe de chemin, regex> : appels Cloudflare notés après la ligne <n>
  count_since "$1" ".service == \"cloudflare\" and .method == \"$2\" and (.path | test(\"$3\")) and ((.query // \"\") | test(\"dry_run=true\") | not)"
}
records() { # <valeur TXT> -> fichier de variables
  jq -n --arg txt "$1" '{manage_edge: true, records: {
    "apex-route":  {name: "@", type: "CNAME", data: "abc123.up.railway.app"},
    "apex-verify": {name: "_railway-verify", type: "TXT", data: $txt},
    "www":         {name: "www", type: "AAAA", data: "100::", proxied: true},
    "app-route":   {name: "app", type: "CNAME", data: "def456.up.railway.app", ttl: 300}
  }}' >"$fx/records.tfvars.json"
}
records "railway-verify=v1"
check "tofu init" tf init -input=false
n=$(ncalls)
check "tofu apply" tf apply -auto-approve -var-file=records.tfvars.json
check "quatre enregistrements créés (POST dns_records)" test "$(cf_count "$n" POST '/dns_records$')" = 4
check "CNAME sur @ accepté, envoyé sous le nom de la zone" test "$(since "$n" | jq -s '[.[] | select(.service == "cloudflare" and .method == "POST" and .body.type == "CNAME" and .body.name == "dryrun.test")] | length')" = 1
check "TXT non proxifié, sans guillemets" test "$(since "$n" | jq -s '[.[] | select(.body.type == "TXT" and .body.proxied == false and .body.content == "railway-verify=v1" and .body.name == "_railway-verify.dryrun.test")] | length')" = 1
check "www : AAAA 100:: proxifié, ttl automatique" test "$(since "$n" | jq -s '[.[] | select(.body.type == "AAAA" and .body.content == "100::" and .body.proxied == true and .body.ttl == 1 and .body.name == "www.dryrun.test")] | length')" = 1
check "app : DNS seul, ttl 300 conservé" test "$(since "$n" | jq -s '[.[] | select(.body.name == "app.dryrun.test" and .body.proxied == false and .body.ttl == 300)] | length')" = 1
check "règle de redirection créée (POST rulesets)" test "$(cf_count "$n" POST '/rulesets$')" = 1
redirect_rule_ok() {
  since "$n" | jq -se '[.[] | select(.service == "cloudflare" and .method == "POST" and (.path | endswith("/rulesets")) and .query == "")][0].body
    | .kind == "zone" and .phase == "http_request_dynamic_redirect"
      and (.rules | length) == 1
      and .rules[0].action == "redirect"
      and .rules[0].expression == "(http.host eq \"www.dryrun.test\")"
      and .rules[0].action_parameters.from_value.status_code == 301
      and .rules[0].action_parameters.from_value.preserve_query_string == true
      and .rules[0].action_parameters.from_value.target_url.expression == "concat(\"https://dryrun.test\", http.request.uri.path)"' >/dev/null
}
check "règle : www -> https://<zone> en 301, chemin et paramètres conservés" redirect_rule_ok
zone_settings_ok() {
  since "$n" | jq -se '[.[] | select(.service == "cloudflare" and .method == "PATCH" and (.path | test("/settings/")))]
    | map({key: (.path | split("/") | last), value: .body.value}) | from_entries
    == {"ssl": "strict", "always_use_https": "on", "min_tls_version": "1.2"}' >/dev/null
}
check "réglages de zone : ssl strict, HTTPS forcé, TLS 1.2 minimum" zone_settings_ok
rc=0
tf plan -detailed-exitcode -var-file=records.tfvars.json || rc=$?
check "plan sans changement : code 0 (rc=$rc)" test "$rc" = 0
records '"railway-verify=v2"'
n=$(ncalls)
check "tofu apply après changement de valeur (TXT entre guillemets)" tf apply -auto-approve -var-file=records.tfvars.json
check "changement de valeur : une seule mise à jour" test "$(($(cf_count "$n" PUT '/dns_records/') + $(cf_count "$n" PATCH '/dns_records/')))" = 1
check "changement de valeur : aucune création ni suppression" test "$(($(cf_count "$n" POST '/dns_records') + $(cf_count "$n" DELETE '/dns_records/')))" = 0
check "guillemets du TXT retirés" test "$(since "$n" | jq -s '[.[] | select(.body.type == "TXT" and .body.content == "railway-verify=v2")] | length')" = 1
rc=0
tf plan -detailed-exitcode -var-file=records.tfvars.json || rc=$?
check "plan sans changement après mise à jour : code 0 (rc=$rc)" test "$rc" = 0
n=$(ncalls)
check "tofu destroy" tf destroy -auto-approve -var-file=records.tfvars.json
check "destruction : quatre DELETE dns_records" test "$(cf_count "$n" DELETE '/dns_records/')" = 4
check "destruction : un DELETE rulesets" test "$(cf_count "$n" DELETE '/rulesets/')" = 1

check "espace de travail vide pour les refus" tf workspace new refus
jq -n '{records: {verify: {name: "_railway-verify", type: "TXT", data: "x", proxied: true}}}' >"$fx/txt-proxied.tfvars.json"
jq -n '{records: {short: {name: "x", type: "TXT", data: "y", ttl: 30}}}' >"$fx/ttl-30.tfvars.json"
jq -n '{zone_id: "not-a-zone-id", records: {a: {name: "a", type: "A", data: "192.0.2.1"}}}' >"$fx/bad-zone-id.tfvars.json"
for bad in txt-proxied ttl-30 bad-zone-id; do
  n=$(ncalls)
  rc=0
  tf plan -var-file="$bad.tfvars.json" || rc=$?
  check "$bad : plan refusé (rc=$rc)" test "$rc" != 0
  check "$bad : aucun appel à Cloudflare" test "$(ncalls)" = "$n"
done
check "message « TXT non proxifiable » affiché" grep -q 'Cloudflare only proxies A, AAAA and CNAME records' "$work/tofu.log"
check "message ttl affiché" grep -q 'Cloudflare requires ttl = 1 (automatic) or 60 <= ttl <= 86400' "$work/tofu.log"
unset TF_VAR_cloudflare_api_url

# ---------------------------------------------------------------- 0. portabilité curl
echo "== 0. portabilité des scripts curl (pas de -H @<(...))"
no_proc_sub_headers() {
  ! grep -rn '@<(' "$root/infra/scripts" "$root/infra/bootstrap" "$root/tests/e2e/run-saas-tenants.sh"
}
check "aucun -H @<( dans infra/ et run-saas-tenants.sh" no_proc_sub_headers
smoke_repo_path_valid() {
  ! grep -Fq 'SMOKE_REPO_PATH:-/}' "$root/tests/e2e/smoke-deployed.sh" &&
    python3 -c 'import re, sys; sys.exit(0 if re.search(r"^repo_path=\$\{SMOKE_REPO_PATH:-/[A-Za-z0-9._-]+/[A-Za-z0-9._-]+\.git\}$", open(sys.argv[1]).read(), re.M) else 1)' \
      "$root/tests/e2e/smoke-deployed.sh"
}
check "smoke-deployed.sh cible un chemin <org>/<repo>.git par défaut" smoke_repo_path_valid
infra_ci_plan_placeholders() {
  grep -Fq 'TF_VAR_ghcr_pull_username=' "$root/.github/workflows/infra-ci.yml" &&
    grep -Fq 'TF_VAR_ghcr_pull_token=' "$root/.github/workflows/infra-ci.yml"
}
check "infra-ci.yml pose des valeurs d'attente plan-only pour ghcr_pull" infra_ci_plan_placeholders
cd_site_deploys_pages() {
  python3 - "$root/.github/workflows/cd-site.yml" <<'PY'
import re, sys
lines = [l for l in open(sys.argv[1], encoding="utf-8") if not l.lstrip().startswith("#")]
text = "".join(lines)
parts = text.split("\n  deploy:", 1)
if len(parts) != 2:
    sys.exit(1)
deploy = parts[1]
b = deploy.find("bash site/scripts/ci.sh")
w = deploy.find("uses: cloudflare/wrangler-action@")
s = deploy.find("tests/e2e/smoke-site.sh")
ok = (0 <= b < w < s
      and re.search(r"uses: cloudflare/wrangler-action@[0-9a-f]{40} # v4\.", deploy)
      and re.search(r"command: pages deploy site/dist --project-name=\$\{\{ env\.PAGES_PROJECT_NAME \}\} --branch=main", deploy[w:s])
      and re.search(r'wranglerVersion: "\d+\.\d+\.\d+"', deploy[w:s])
      and "apiToken: ${{ secrets.CLOUDFLARE_API_TOKEN }}" in deploy[w:s]
      and "accountId: ${{ vars.CLOUDFLARE_ACCOUNT_ID }}" in deploy[w:s]
      and "SMOKE_RETRIES=" in deploy[w:s + 40]
      and not re.search(r"railway|RAILWAY", deploy))
sys.exit(0 if ok else 1)
PY
}
check "cd-site.yml : build, wrangler-action (pages deploy site/dist) puis smoke-site.sh, plus rien de Railway" cd_site_deploys_pages

# ---------------------------------------------------------------- 8. racines et domaines
echo "== 8. validité des racines OpenTofu et découpage des domaines"
validate_root() { # <racine> : init sans état distant ni écriture dans le dépôt, puis validate
  local r=$1 data
  data=$work/tfdata-$(basename "$r")
  TF_DATA_DIR=$data "$tofu_bin" -chdir="$root/$r" init -backend=false -input=false -lockfile=readonly -no-color >>"$work/tofu.log" 2>&1 &&
    TF_DATA_DIR=$data "$tofu_bin" -chdir="$root/$r" validate -no-color >>"$work/tofu.log" 2>&1
}
for r in infra/envs/oss-demo infra/envs/site infra/envs/staging infra/envs/prod; do
  check "tofu validate $r" validate_root "$r"
done
prod_web_domain_is_app() {
  python3 - "$root/infra/envs/prod/variables.tf" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'variable "web_domain" \{.*?default\s*=\s*"([^"]*)"', text, re.S)
sys.exit(0 if m and m.group(1) == "app.gitfacet.com" else 1)
PY
}
check "prod : web_domain par défaut = app.gitfacet.com" prod_web_domain_is_app
site_domain_is_apex() {
  python3 - "$root/infra/envs/site/variables.tf" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'variable "site_domain" \{.*?default\s*=\s*"([^"]*)"', text, re.S)
sys.exit(0 if m and m.group(1) == "gitfacet.com" else 1)
PY
}
check "site : site_domain par défaut = gitfacet.com (apex)" site_domain_is_apex
site_records_ok() {
  python3 - "$root/infra/envs/site/main.tf" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
def block(key):
    m = re.search(key + r' = \{(.*?)\n    \}', text, re.S)
    return m.group(1) if m else ""
www, route = block("landing-www"), block("landing-route")
ok = ('data    = "100::"' in www and 'proxied = true' in www and 'type    = "AAAA"' in www
      and 'name    = "@"' in route and '"CNAME"' in route and 'proxied = true' in route
      and 'data    = cloudflare_pages_project.landing.subdomain' in route
      and 'landing-verify' not in text and '_railway-verify' not in text
      and 'resource "cloudflare_pages_project" "landing"' in text
      and 'resource "cloudflare_pages_domain" "landing"' in text
      and 'production_branch = "main"' in text
      and not re.search(r'^resource "railway_', text, re.M)
      and re.search(r'removed \{\s*from = railway_project\.this\s*lifecycle \{\s*destroy = false', text)
      and 'module "edge"' in text and 'canonical_host = var.site_domain' in text)
sys.exit(0 if ok else 1)
PY
}
check "site : Pages (projet + domaine), apex CNAME proxifié vers .pages.dev, www AAAA 100::, plus de TXT Railway" site_records_ok
site_no_restapi() {
  ! grep -rn 'restapi' "$root/infra/envs/site"
}
check "site : plus aucun bouchon ni bloc restapi (état GoDaddy déjà oublié)" site_no_restapi
no_proxied_outside_site() {
  ! grep -rn 'proxied[[:space:]]*=[[:space:]]*true' "$root/infra/envs/oss-demo" "$root/infra/envs/staging" \
    "$root/infra/envs/prod" "$root/infra/modules/railway"
}
check "oss-demo, staging, prod : aucun enregistrement proxifié (git push/clone > 100 Mo)" no_proxied_outside_site

# ---------------------------------------------------------------- 9. smoke-site.sh hors ligne
echo "== 9. tests/e2e/smoke-site.sh contre une fausse landing locale"
cat >"$work/fake-site.py" <<'PY'
# Fausse landing : <mode> <fichier de port> [cible]. Modes : ok, asset404, nocsp ; redirect
# modes (what Cloudflare answers on www), towards <cible>: redirect (301, path and query kept),
# redirect302 (302), redirect-dropquery (301, query string lost).
import http.server, os, sys

MODE, PORT_FILE = sys.argv[1], sys.argv[2]
TARGET = sys.argv[3] if len(sys.argv) > 3 else ""
PAGE = (b'<!DOCTYPE html><html><head><link rel="stylesheet" href="/_astro/index.abc123.css">'
        b'</head><body><h1>GitFacet</h1><p>Coding agent as company brain</p></body></html>')

class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, code, body, ctype):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        if MODE != "nocsp":
            self.send_header("Content-Security-Policy", "default-src 'self'")
        self.send_header("X-Frame-Options", "DENY")
        self.end_headers()
        self.wfile.write(body)

    def redirect(self, code, location):
        self.send_response(code)
        self.send_header("Location", location)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        if MODE == "redirect":
            self.redirect(301, TARGET + self.path)
        elif MODE == "redirect302":
            self.redirect(302, TARGET + self.path)
        elif MODE == "redirect-dropquery":
            self.redirect(301, TARGET + self.path.split("?", 1)[0])
        elif self.path == "/healthz":
            self.send(200, b"ok\n", "text/plain")
        elif self.path == "/":
            self.send(200, PAGE, "text/html")
        elif self.path == "/_astro/index.abc123.css" and MODE != "asset404":
            self.send(200, b"body{}", "text/css")
        else:
            self.send(404, b"absent", "text/plain")

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(PORT_FILE + ".tmp", "w") as f:
    f.write(str(srv.server_address[1]))
os.replace(PORT_FILE + ".tmp", PORT_FILE)
srv.serve_forever()
PY
start_fake() { # <mode> <fichier de port> [cible] : lance un faux serveur ; pid dans fake_pid, port dans fake_port
  python3 -I "$work/fake-site.py" "$@" &
  fake_pid=$!
  fake_port=''
  for _ in $(seq 1 50); do [[ -s $2 ]] && break; sleep 0.1; done
  fake_port=$(cat "$2" 2>/dev/null || true)
  [[ -n $fake_port ]]
}
stop_fake() { # <pid>
  kill "$1" 2>/dev/null || true
  wait "$1" 2>/dev/null || true
}
smoke_site() { # <mode> [mode de redirection] : fausse landing (+ faux www), puis smoke-site.sh ; rend son code
  local mode=$1 redirect=${2:-} log site_pid www_pid='' site_port rc=0
  log=$work/smoke-site-$mode${redirect:+-$redirect}.log
  start_fake "$mode" "$work/fake-$mode-${redirect:-none}.port" || return 99
  site_pid=$fake_pid site_port=$fake_port
  if [[ -n $redirect ]]; then
    if ! start_fake "$redirect" "$work/fake-www-$redirect.port" "http://127.0.0.1:$site_port"; then
      stop_fake "$site_pid"
      return 99
    fi
    www_pid=$fake_pid
    SITE_REDIRECT_FROM=http://127.0.0.1:$fake_port SMOKE_RETRIES=3 SMOKE_SLEEP=0 \
      bash "$root/tests/e2e/smoke-site.sh" "http://127.0.0.1:$site_port" >"$log" 2>&1 || rc=$?
  else
    env -u SITE_REDIRECT_FROM SMOKE_RETRIES=3 SMOKE_SLEEP=0 \
      bash "$root/tests/e2e/smoke-site.sh" "http://127.0.0.1:$site_port" >"$log" 2>&1 || rc=$?
  fi
  [[ -z $www_pid ]] || stop_fake "$www_pid"
  stop_fake "$site_pid"
  return "$rc"
}
check "smoke-site.sh : fausse landing conforme acceptée" smoke_site ok
check "smoke-site.sh : URL locale, redirection www sautée" grep -q 'SAUTÉ  redirection www' "$work/smoke-site-ok.log"
rc=0
smoke_site asset404 || rc=$?
check "smoke-site.sh : asset /_astro/ en 404 refusé, code 1 (rc=$rc)" test "$rc" = 1
check "smoke-site.sh : l'échec nomme l'asset" grep -q '/_astro/index.abc123.css : code 404' "$work/smoke-site-asset404.log"
rc=0
smoke_site nocsp || rc=$?
check "smoke-site.sh : CSP absente refusée, code 1 (rc=$rc)" test "$rc" = 1
check "smoke-site.sh : l'échec nomme la CSP" grep -q 'Content-Security-Policy absent' "$work/smoke-site-nocsp.log"
check "smoke-site.sh : redirection www 301 (chemin et paramètres conservés) acceptée" smoke_site ok redirect
check "smoke-site.sh : redirection vérifiée sur / et /healthz?smoke=1" \
  test "$(grep -c ' : 301 -> http://127.0.0.1:' "$work/smoke-site-ok-redirect.log")" = 2
rc=0
smoke_site ok redirect302 || rc=$?
check "smoke-site.sh : redirection 302 refusée, code 1 (rc=$rc)" test "$rc" = 1
rc=0
smoke_site ok redirect-dropquery || rc=$?
check "smoke-site.sh : paramètres perdus par la redirection refusés, code 1 (rc=$rc)" test "$rc" = 1
# shellcheck disable=SC2016 # literal ${…} searched or evaluated in a child shell
smoke_site_defaults() {
  grep -Fxq 'base=${1:-https://gitfacet.com}' "$root/tests/e2e/smoke-site.sh" &&
    grep -Fq 'redirect_from=${SITE_REDIRECT_FROM-https://www.gitfacet.com}' "$root/tests/e2e/smoke-site.sh"
}
check "smoke-site.sh : défaut https://gitfacet.com, redirection depuis https://www.gitfacet.com" smoke_site_defaults

# ---------------------------------------------------------------- 10. Cloudflare invariants
echo "== 10. workflows and scripts: Cloudflare only, no GoDaddy left"
wf=$root/.github/workflows
no_godaddy_left() {
  [[ ! -e $root/infra/scripts/godaddy-clear-default-www.sh && ! -e $root/infra/scripts/godaddy-dns-audit.sh ]] &&
    ! grep -rniE 'godaddy' "$wf" "$root/infra/scripts" "$root/infra/modules" "$root/infra/tests/dns-fixture"
}
check "aucune référence GoDaddy dans les workflows, scripts, modules et la racine de test" no_godaddy_left
# shellcheck disable=SC2016 # literal ${…} searched or evaluated in a child shell
cloudflare_env_ok() { # <workflow> : secret et variable Cloudflare tirés de secrets.* et vars.*, autant de l'un que de l'autre
  local f=$1 tok zone any_tok any_zone
  tok=$(grep -c '^ *CLOUDFLARE_API_TOKEN: \${{ secrets\.CLOUDFLARE_API_TOKEN }}$' "$f" || true)
  zone=$(grep -c '^ *CLOUDFLARE_ZONE_ID: \${{ vars\.CLOUDFLARE_ZONE_ID }}$' "$f" || true)
  any_tok=$(grep -c 'CLOUDFLARE_API_TOKEN:' "$f" || true)
  any_zone=$(grep -c 'CLOUDFLARE_ZONE_ID:' "$f" || true)
  [[ $tok -ge 1 && $tok == "$zone" && $tok == "$any_tok" && $zone == "$any_zone" ]]
}
check "infra-ci.yml : CLOUDFLARE_API_TOKEN (secret) et CLOUDFLARE_ZONE_ID (variable) à chaque job tofu" cloudflare_env_ok "$wf/infra-ci.yml"
check "cd-saas.yml : CLOUDFLARE_API_TOKEN (secret) et CLOUDFLARE_ZONE_ID (variable) à chaque job tofu" cloudflare_env_ok "$wf/cd-saas.yml"
# shellcheck disable=SC2016 # literal ${…} searched or evaluated in a child shell
tofu_env_maps_cloudflare() {
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" CLOUDFLARE_API_TOKEN=tok-dry-run CLOUDFLARE_ZONE_ID=zone-dry-run \
    CLOUDFLARE_ACCOUNT_ID=account-dry-run GODADDY_API_TOKEN=must-not-be-used bash -c '
      source "$1"
      [[ $TF_VAR_cloudflare_api_token == tok-dry-run && $TF_VAR_cloudflare_zone_id == zone-dry-run &&
        $TF_VAR_cloudflare_account_id == account-dry-run && -z ${TF_VAR_godaddy_api_token:-} ]]
    ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh : CLOUDFLARE_API_TOKEN, CLOUDFLARE_ZONE_ID et CLOUDFLARE_ACCOUNT_ID traduits, GODADDY_API_TOKEN ignoré" tofu_env_maps_cloudflare
infra_ci_account_id() { # plan and apply-site jobs, from the repository variable
  python3 - "$wf/infra-ci.yml" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
jobs = dict(re.findall(r"\n  ([a-z-]+):\n(.*?)(?=\n  [a-z-]+:\n|\Z)", text, re.S))
line = "CLOUDFLARE_ACCOUNT_ID: ${{ vars.CLOUDFLARE_ACCOUNT_ID }}"
ok = all(line in jobs.get(j, "") for j in ("plan", "apply-site")) and text.count("CLOUDFLARE_ACCOUNT_ID:") == 2
sys.exit(0 if ok else 1)
PY
}
check "infra-ci.yml : CLOUDFLARE_ACCOUNT_ID (variable) aux jobs plan et apply-site" infra_ci_account_id
cd_site_apex_default() {
  [[ $(grep -c 'SITE_PUBLIC_URL:-https://gitfacet.com}' "$wf/cd-site.yml") == 1 ]] &&
    ! grep -q 'SITE_PUBLIC_URL:-https://www\.' "$wf/cd-site.yml" &&
    ! grep -q 'railway-domain-status.sh\|SITE_RAILWAY_PROJECT_NAME' "$wf/cd-site.yml" &&
    grep -Fq "vars.SITE_PAGES_PROJECT_NAME || 'gitfacet-site'" "$wf/cd-site.yml"
}
check "cd-site.yml : SITE_PUBLIC_URL par défaut https://gitfacet.com, projet Pages gitfacet-site par défaut" cd_site_apex_default
workflows_pinned() {
  local f
  for f in "$wf/infra-ci.yml" "$wf/cd-saas.yml" "$wf/cd-site.yml"; do
    ! grep -E '^\s*-?\s*uses:' "$f" | grep -vE 'uses: [^@]+@[0-9a-f]{40}( |$)' || return 1
    [[ $(grep -c 'uses: actions/checkout@' "$f") == $(grep -c 'persist-credentials: false' "$f") ]] || return 1
  done
}
check "infra-ci, cd-saas, cd-site : actions épinglées sur 40 caractères, persist-credentials: false" workflows_pinned
check "verify-public-export.sh : CLOUDFLARE_API_TOKEN interdit dans l'export public" \
  grep -q 'CLOUDFLARE_API_TOKEN' "$root/tests/ci/verify-public-export.sh"

# ---------------------------------------------------------------- 11. Railway -> Cloudflare Pages state migration
# The real envs/site root (only its pg backend is replaced by a local one) is planned against the
# state it holds today: the Cloudflare records and edge of the Railway era, written here by a real
# apply of modules/dns and modules/site-edge against the fake Cloudflare (zone gitfacet.com), plus
# the three Railway resources (synthetic: the fake Railway does not speak the IaC API of the
# lachieh/railway provider). Plans run with -refresh=false: refreshing a Railway resource would
# call Railway, and terraform-community-providers/railway always calls backboard.railway.app.
# Every request for a non-local host goes through the egress sink of mock-apis.py (HTTPS_PROXY),
# which records and refuses it. The apply is targeted at what does not touch Railway: the Pages
# project and domain, the DNS records and the forgotten Railway project. The two Railway
# destructions stay for the real apply (infra-ci, apply = site).
echo "== 11. migration de l'état envs/site : Railway -> Cloudflare Pages"
mig=$work/site-migration
before=$work/site-before
mkdir -p "$mig" "$before"
for f in "$root"/infra/envs/site/*.tf; do
  [[ $(basename "$f") == backend.tf ]] && continue
  sed "s#\"../../modules/#\"$root/infra/modules/#" "$f" >"$mig/$(basename "$f")"
done
cp "$root/infra/envs/site/.terraform.lock.hcl" "$mig/"
printf 'terraform {\n  backend "local" {}\n}\n' >"$mig/backend_override.tf"
# Railway-era DNS and edge of envs/site (same module addresses), applied for real.
cat >"$before/main.tf" <<EOF
terraform {
  required_providers {
    cloudflare = { source = "cloudflare/cloudflare", version = "~> 5.0" }
  }
}
variable "cloudflare_api_token" {
  type      = string
  sensitive = true
}
variable "cloudflare_api_url" { type = string }
variable "cloudflare_zone_id" { type = string }
provider "cloudflare" {
  api_token = var.cloudflare_api_token
  base_url  = var.cloudflare_api_url
}
module "dns" {
  source  = "$root/infra/modules/dns"
  zone_id = var.cloudflare_zone_id
  zone    = "gitfacet.com"
  records = {
    landing-route  = { name = "@", type = "CNAME", data = "ab12cd34.up.railway.app" }
    landing-verify = { name = "_railway-verify", type = "TXT", data = "railway-verify=0123abcd" }
    landing-www    = { name = "www", type = "AAAA", data = "100::", ttl = 1, proxied = true }
  }
}
module "edge" {
  source         = "$root/infra/modules/site-edge"
  zone_id        = var.cloudflare_zone_id
  canonical_host = "gitfacet.com"
}
EOF
cp "$root/infra/tests/dns-fixture/.terraform.lock.hcl" "$before/"
cf_vars=("TF_VAR_cloudflare_api_token=$cf_token" "TF_VAR_cloudflare_zone_id=$site_zone_id"
  "TF_VAR_cloudflare_account_id=$cf_account_id" "TF_VAR_cloudflare_api_url=$CLOUDFLARE_API_URL")
apply_before() {
  {
    env "${cf_vars[@]}" "$tofu_bin" -chdir="$before" init -input=false -no-color &&
      env "${cf_vars[@]}" "$tofu_bin" -chdir="$before" apply -auto-approve -no-color
  } >>"$work/tofu.log" 2>&1
}
check "état d'avant : enregistrements et bord Cloudflare de l'ère Railway appliqués (faux Cloudflare)" apply_before
python3 - "$before/terraform.tfstate" "$mig/terraform.tfstate" <<'PY'
# Adds the three Railway resources of envs/site to the Railway-era Cloudflare state.
import json, sys, uuid

state = json.load(open(sys.argv[1], encoding="utf-8"))
project, env, service = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
lachieh = 'provider["registry.opentofu.org/lachieh/railway"]'
community = 'provider["registry.opentofu.org/terraform-community-providers/railway"]'
state["resources"] += [
    {"mode": "managed", "type": "railway_project", "name": "this", "provider": lachieh, "instances": [{
        "schema_version": 0, "sensitive_attributes": [], "attributes": {
            "id": project, "name": "gitfacet-site", "workspace_id": "0bd3c23c-5f19-401e-9671-801c378e8e30",
            "default_environment_id": env, "default_environment_name": "production"}}]},
    {"mode": "managed", "type": "railway_service", "name": "landing", "provider": lachieh, "instances": [{
        "schema_version": 0, "sensitive_attributes": [], "dependencies": ["railway_project.this"], "attributes": {
            "id": f"{env}/landing", "railway_id": service, "name": "landing", "environment_id": env,
            "project_id": project}}]},
    {"mode": "managed", "type": "railway_custom_domain", "name": "landing", "provider": community, "instances": [{
        "schema_version": 0, "sensitive_attributes": [],
        "dependencies": ["railway_project.this", "railway_service.landing"], "attributes": {
            "id": str(uuid.uuid4()), "domain": "gitfacet.com", "environment_id": env, "service_id": service,
            "project_id": project, "target_port": 8080, "host_label": "", "zone": "gitfacet.com",
            "dns_record_value": "ab12cd34.up.railway.app", "verification_host_label": "_railway-verify",
            "verification_record_value": "railway-verify=0123abcd"}}]},
]
state["serial"] += 1
json.dump(state, open(sys.argv[2], "w", encoding="utf-8"), indent=2)
PY
mtf() { # tofu in the migration copy: fake Cloudflare, egress sink as proxy, no real secret
  env TF_VAR_railway_token=dry-run "${cf_vars[@]}" \
    HTTPS_PROXY="$EGRESS_PROXY" HTTP_PROXY="$EGRESS_PROXY" https_proxy="$EGRESS_PROXY" http_proxy="$EGRESS_PROXY" \
    NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost \
    "$tofu_bin" -chdir="$mig" "$@" -no-color
}
egress_since() { count_since "$1" '.service == "egress"'; }
railway_since() { count_since "$1" '.service == "railway"'; }
# Providers are downloaded before the egress sink is in place.
init_mig() { "$tofu_bin" -chdir="$mig" init -input=false -lockfile=readonly -no-color >>"$work/tofu.log" 2>&1; }
check "init de la copie de envs/site (backend local)" init_mig

n=$(ncalls)
rc=0
mtf plan -refresh=false -out=migration.plan >"$work/migration-plan.log" 2>&1 || rc=$?
check "plan complet de envs/site sur l'état Railway : code 0 (rc=$rc)" test "$rc" = 0
mtf show -json migration.plan >"$work/migration-plan.json" 2>>"$work/tofu.log" || true
plan_actions() { # -> {address: actions joined by "+"}, every change except no-op
  jq -c '[.resource_changes[] | select(.change.actions != ["no-op"]) | {key: .address, value: (.change.actions | join("+"))}] | from_entries' \
    "$work/migration-plan.json"
}
check "plan : railway_project.this oublié (forget), jamais détruit" \
  test "$(plan_actions | jq -r '.["railway_project.this"]')" = forget
check "plan : service et domaine Railway de la landing détruits" \
  test "$(plan_actions | jq -c '[.["railway_service.landing"], .["railway_custom_domain.landing"]]')" = '["delete","delete"]'
check "plan : TXT _railway-verify détruit" \
  test "$(plan_actions | jq -r '.["module.dns.cloudflare_dns_record.record[\"landing-verify\"]"]')" = delete
check "plan : projet et domaine Cloudflare Pages créés" \
  test "$(plan_actions | jq -c '[.["cloudflare_pages_project.landing"], .["cloudflare_pages_domain.landing"]]')" = '["create","create"]'
check "plan : CNAME de l'apex modifié sur place (ni recréé ni détruit)" \
  test "$(plan_actions | jq -r '.["module.dns.cloudflare_dns_record.record[\"landing-route\"]"]')" = update
check "plan : rien d'autre ne change (www et bord Cloudflare intacts)" \
  test "$(plan_actions | jq 'length')" = 7
check "plan : projet Pages gitfacet-site, branche de production main" jq -e \
  '[.resource_changes[] | select(.address == "cloudflare_pages_project.landing")][0].change.after
   | .name == "gitfacet-site" and .production_branch == "main" and .account_id == "'"$cf_account_id"'"' \
  "$work/migration-plan.json"
check "plan : domaine Pages = gitfacet.com sur le projet gitfacet-site" jq -e \
  '[.resource_changes[] | select(.address == "cloudflare_pages_domain.landing")][0].change.after
   | .name == "gitfacet.com" and .project_name == "gitfacet-site"' "$work/migration-plan.json"
check "plan : apex CNAME proxifié vers le sous-domaine Pages (connu à l'application)" jq -e \
  '[.resource_changes[] | select(.address == "module.dns.cloudflare_dns_record.record[\"landing-route\"]")][0]
   | .change.after.name == "gitfacet.com" and .change.after.type == "CNAME" and .change.after.proxied == true
     and .change.after.ttl == 1 and .change.after_unknown.content == true
     and .change.before.content == "ab12cd34.up.railway.app" and .change.before.proxied == false' \
  "$work/migration-plan.json"
check "plan : « 3 to destroy, 1 to forget » annoncé" grep -q '3 to destroy, 1 to forget' "$work/migration-plan.log"
check "plan : aucune requête sortante (ni Railway ni Cloudflare réels)" test "$(egress_since "$n")" = 0
check "plan : aucun appel au faux Railway" test "$(railway_since "$n")" = 0

n=$(ncalls)
rc=0
mtf apply -auto-approve -refresh=false -target=railway_project.this -target=cloudflare_pages_project.landing \
  -target=cloudflare_pages_domain.landing -target=module.dns -target=module.edge \
  >"$work/migration-apply.log" 2>&1 || rc=$?
check "apply ciblé (tout sauf les destructions Railway) : code 0 (rc=$rc)" test "$rc" = 0
check "apply : « 1 forgotten »" grep -q '1 destroyed, 1 forgotten' "$work/migration-apply.log"
check "apply : projet Pages créé (POST pages/projects)" jq -se \
  '[.[] | select(.service == "cloudflare" and .method == "POST" and (.path | endswith("/accounts/'"$cf_account_id"'/pages/projects")))]
   | length == 1 and .[0].body.name == "gitfacet-site" and .[0].body.production_branch == "main"' \
  < <(since "$n")
check "apply : domaine gitfacet.com ajouté au projet" test "$(count_since "$n" \
  '.service == "cloudflare" and .method == "POST" and (.path | endswith("/pages/projects/gitfacet-site/domains")) and .body.name == "gitfacet.com"')" = 1
check "apply : apex CNAME -> gitfacet-site.pages.dev, proxifié" test "$(count_since "$n" \
  '.service == "cloudflare" and (.method == "PUT" or .method == "PATCH") and (.path | test("/zones/'"$site_zone_id"'/dns_records/"))
   and .body.content == "gitfacet-site.pages.dev" and .body.proxied == true')" = 1
check "apply : TXT _railway-verify supprimé chez Cloudflare" test "$(count_since "$n" \
  '.service == "cloudflare" and .method == "DELETE" and (.path | test("/zones/'"$site_zone_id"'/dns_records/"))')" = 1
check "apply : railway_project.this absent de l'état" \
  test "$(jq '[.resources[] | select(.type == "railway_project")] | length' "$mig/terraform.tfstate")" = 0
check "apply : aucune requête sortante, aucun appel au faux Railway" \
  test "$(egress_since "$n")/$(railway_since "$n")" = 0/0
check "apply : sorties pages_project_name et pages_subdomain" \
  test "$(mtf output -json | jq -r '[.pages_project_name.value, .pages_subdomain.value] | join(" ")')" \
  = 'gitfacet-site gitfacet-site.pages.dev'

n=$(ncalls)
rc=0
mtf plan -refresh=false -out=after.plan >"$work/migration-after.log" 2>&1 || rc=$?
mtf show -json after.plan >"$work/migration-after.json" 2>>"$work/tofu.log" || true
check "plan suivant : code 0 (rc=$rc)" test "$rc" = 0
check "plan suivant : seules restent les deux destructions Railway" jq -e \
  '[.resource_changes[] | select(.change.actions != ["no-op"]) | {key: .address, value: (.change.actions | join("+"))}] | from_entries
   == {"railway_service.landing": "delete", "railway_custom_domain.landing": "delete"}' "$work/migration-after.json"
rc=0
mtf plan -detailed-exitcode -target=cloudflare_pages_project.landing -target=cloudflare_pages_domain.landing \
  -target=module.dns -target=module.edge >"$work/migration-refresh.log" 2>&1 || rc=$?
check "plan avec relecture du faux Cloudflare (Pages, DNS, bord) : aucun changement, code 0 (rc=$rc)" test "$rc" = 0
check "plans suivants : aucune requête sortante" test "$(egress_since "$n")" = 0

# ---------------------------------------------------------------- 7. migrations
echo "== 7. migrations Postgres"
mig=$root/web/scripts/test-migrations.sh
if [[ ${DRY_RUN_SKIP_DOCKER:-0} == 1 ]]; then
  echo "SAUTÉ  migrations (DRY_RUN_SKIP_DOCKER=1)"
elif [[ ! -f $mig ]]; then
  echo "SAUTÉ  migrations : déléguées à web/scripts/test-migrations.sh (lot web), absent de cette copie"
else
  check "web/scripts/test-migrations.sh" bash "$mig"
fi

echo
echo "dry-run : $passed OK, $failed ÉCHEC"
if ((failed > 0)); then
  echo "--- journal tofu (fin) ---"
  tail -n 60 "$work/tofu.log" 2>/dev/null || true
  exit 1
fi
