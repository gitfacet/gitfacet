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
# Step 11: migration of the envs/site state from GoDaddy (Mastercard/restapi) to Cloudflare:
# removed { destroy = false } forgets the two GoDaddy records without any outgoing request.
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
  CLOUDFLARE_ZONE_ID TF_VAR_cloudflare_zone_id

python3 "$root/infra/tests/mock-apis.py" serve "$work/mock" "$work/ready.json" &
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
cf_zone_id=0123456789abcdef0123456789abcdef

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
cd_site_waits_for_domain() {
  python3 - "$root/.github/workflows/cd-site.yml" <<'PY'
import sys
lines = [l for l in open(sys.argv[1], encoding="utf-8") if not l.lstrip().startswith("#")]
text = "".join(lines)
parts = text.split("\n  deploy:", 1)
if len(parts) != 2:
    sys.exit(1)
deploy = parts[1]
w = deploy.find("infra/scripts/railway-domain-status.sh")
s = deploy.find("tests/e2e/smoke-site.sh")
sys.exit(0 if 0 <= w < s and "--wait" in deploy[w:s] else 1)
PY
}
check "cd-site.yml attend railway-domain-status.sh --wait avant smoke-site.sh" cd_site_waits_for_domain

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
www, route, verify = block("landing-www"), block("landing-route"), block("landing-verify")
ok = ('data    = "100::"' in www and 'proxied = true' in www and 'type    = "AAAA"' in www
      and '"CNAME"' in route and 'proxied' not in route and '"TXT"' in verify and 'proxied' not in verify
      and 'module "edge"' in text and 'canonical_host = var.site_domain' in text)
sys.exit(0 if ok else 1)
PY
}
check "site : apex CNAME et TXT en DNS seul, www AAAA 100:: proxifié, module edge appelé" site_records_ok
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
    GODADDY_API_TOKEN=must-not-be-used bash -c '
      source "$1"
      [[ $TF_VAR_cloudflare_api_token == tok-dry-run && $TF_VAR_cloudflare_zone_id == zone-dry-run && -z ${TF_VAR_godaddy_api_token:-} ]]
    ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh : CLOUDFLARE_API_TOKEN et CLOUDFLARE_ZONE_ID traduits, GODADDY_API_TOKEN ignoré" tofu_env_maps_cloudflare
cd_site_apex_default() {
  [[ $(grep -c 'SITE_PUBLIC_URL:-https://gitfacet.com}' "$wf/cd-site.yml") == 2 ]] &&
    ! grep -q 'SITE_PUBLIC_URL:-https://www\.' "$wf/cd-site.yml" &&
    grep -q 'railway-domain-status.sh .*--wait 1800' "$wf/cd-site.yml"
}
check "cd-site.yml : SITE_PUBLIC_URL par défaut https://gitfacet.com, attente du domaine conservée" cd_site_apex_default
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

# ---------------------------------------------------------------- 11. GoDaddy -> Cloudflare state migration
# The real envs/site root (only its pg backend is replaced by a local one) is planned against a
# synthetic state holding exactly the two records created by Mastercard/restapi. Every request
# for a non-local host goes through the egress sink of mock-apis.py (HTTPS_PROXY), which records
# and refuses it: the checks below prove that no request left for GoDaddy (or anyone else).
# The full apply would create the Railway project for real, so the apply is targeted at the
# forgotten records: it is the step that rewrites the state.
echo "== 11. migration de l'état envs/site : GoDaddy (restapi) -> Cloudflare, sans secret GoDaddy"
mig=$work/site-migration
mkdir -p "$mig"
for f in "$root"/infra/envs/site/*.tf; do
  [[ $(basename "$f") == backend.tf ]] && continue
  sed "s#\"../../modules/#\"$root/infra/modules/#" "$f" >"$mig/$(basename "$f")"
done
cp "$root/infra/envs/site/.terraform.lock.hcl" "$mig/"
printf 'terraform {\n  backend "local" {}\n}\n' >"$mig/backend_override.tf"
python3 - "$mig/terraform.tfstate" <<'PY'
# Synthetic envs/site state: module.dns.restapi_object.record["landing-route"] and
# ["landing-verify"], as written by Mastercard/restapi 3.0.0 against the GoDaddy v3 API.
import json, sys, uuid

def inst(key, name, typ, data, rid):
    zone = "/zones/gitfacet.com/dns-records"
    return {"index_key": key, "schema_version": 0, "sensitive_attributes": [], "attributes": {
        "api_data": {"data": data, "name": name, "recordId": rid, "ttl": "600", "type": typ},
        "api_response": json.dumps({"recordId": rid, "name": name, "type": typ, "data": data, "ttl": 600}),
        "create_method": None, "create_path": None, "create_response": None,
        "data": json.dumps({"data": data, "name": name, "ttl": 600, "type": typ}, separators=(",", ":")),
        "debug": None, "destroy_data": None, "destroy_method": "DELETE", "destroy_path": zone + "/{id}",
        "force_new": None, "id": rid, "id_attribute": "recordId", "ignore_all_server_changes": None,
        "ignore_changes_to": None, "ignore_server_additions": True, "object_id": None, "path": zone,
        "query_string": None, "read_data": None, "read_method": None, "read_path": zone,
        "read_search": {"query_string": f"type={typ}&name={name}&pageSize=100", "results_key": "items",
                        "search_key": "recordId", "search_value": "{id}"},
        "update_data": None, "update_method": "PUT", "update_path": zone + "/{id}"}}

state = {"version": 4, "terraform_version": "1.13.11", "serial": 12, "lineage": str(uuid.uuid4()),
         "outputs": {}, "check_results": None, "resources": [{
             "module": "module.dns", "mode": "managed", "type": "restapi_object", "name": "record",
             "provider": 'provider["registry.opentofu.org/mastercard/restapi"].godaddy',
             "instances": [
                 inst("landing-route", "www", "CNAME", "ab12cd34.up.railway.app", str(uuid.uuid4())),
                 inst("landing-verify", "_railway-verify.www", "TXT", "railway-verify=0123abcd", str(uuid.uuid4())),
             ]}]}
with open(sys.argv[1], "w", encoding="utf-8") as f:
    json.dump(state, f, indent=2)
PY
cp "$mig/terraform.tfstate" "$work/site-migration.tfstate.orig"
mtf() { # tofu in the migration copy: no GoDaddy secret, fake Cloudflare, egress sink as proxy
  env -u GODADDY_API_TOKEN -u TF_VAR_godaddy_api_token \
    TF_VAR_railway_token=dry-run TF_VAR_cloudflare_api_token=$cf_token TF_VAR_cloudflare_zone_id=$cf_zone_id \
    TF_VAR_cloudflare_api_url="$CLOUDFLARE_API_URL" \
    HTTPS_PROXY="$EGRESS_PROXY" HTTP_PROXY="$EGRESS_PROXY" https_proxy="$EGRESS_PROXY" http_proxy="$EGRESS_PROXY" \
    NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost \
    "$tofu_bin" -chdir="$mig" "$@" -no-color
}
egress_since() { count_since "$1" '.service == "egress"'; }
# Providers are downloaded before the egress sink is in place.
check "init de la copie de envs/site (backend local)" \
  "$tofu_bin" -chdir="$mig" init -input=false -lockfile=readonly -no-color >>"$work/tofu.log" 2>&1

n=$(ncalls)
rc=0
mtf plan -out=migration.plan >"$work/migration-plan.log" 2>&1 || rc=$?
check "plan complet de envs/site sur l'état GoDaddy : code 0 (rc=$rc)" test "$rc" = 0
mtf show -json migration.plan >"$work/migration-plan.json" 2>>"$work/tofu.log" || true
forgets_ok() {
  jq -e '[.resource_changes[] | select(.change.actions == ["forget"]) | .address] | sort
    == ["module.dns.restapi_object.record[\"landing-route\"]", "module.dns.restapi_object.record[\"landing-verify\"]"]' \
    "$work/migration-plan.json" >/dev/null
}
check "plan : exactement les deux enregistrements GoDaddy oubliés (forget)" forgets_ok
check "plan : aucune destruction" jq -e '[.resource_changes[] | select(.change.actions | index("delete"))] | length == 0' "$work/migration-plan.json"
check "plan : landing-route, landing-verify et landing-www créés chez Cloudflare" jq -e \
  '[.resource_changes[] | select(.type == "cloudflare_dns_record" and .change.actions == ["create"]) | .index] | sort == ["landing-route", "landing-verify", "landing-www"]' \
  "$work/migration-plan.json"
check "plan : landing-www proxifié, les deux autres en DNS seul" jq -e \
  '[.resource_changes[] | select(.type == "cloudflare_dns_record") | {key: .index, value: .change.after.proxied}] | from_entries
   == {"landing-route": false, "landing-verify": false, "landing-www": true}' "$work/migration-plan.json"
# Name and target of the apex CNAME come from Railway, unknown until apply.
check "plan : apex en CNAME (cible Railway), www en AAAA 100::" jq -e \
  '[.resource_changes[] | select(.type == "cloudflare_dns_record") | {key: .index, value: [.change.after.name, .change.after.type, .change.after.content]}] | from_entries
   | .["landing-route"][1] == "CNAME" and .["landing-www"] == ["www.gitfacet.com", "AAAA", "100::"]' \
  "$work/migration-plan.json"
check "plan : domaine Railway de la landing = gitfacet.com" jq -e \
  '[.resource_changes[] | select(.address == "railway_custom_domain.landing")][0].change.after.domain == "gitfacet.com"' \
  "$work/migration-plan.json"
check "plan : « 2 to forget » annoncé" grep -q '0 to destroy, 2 to forget' "$work/migration-plan.log"
check "plan : aucune requête sortante (ni GoDaddy ni Railway)" test "$(egress_since "$n")" = 0
check "plan : aucune requête vers api.godaddy.com" test "$(count_since "$n" '(.host // "") | test("godaddy")')" = 0

n=$(ncalls)
rc=0
mtf apply -auto-approve -target=module.dns.restapi_object.record >"$work/migration-apply.log" 2>&1 || rc=$?
check "apply ciblé sur les enregistrements GoDaddy : code 0 (rc=$rc)" test "$rc" = 0
check "apply : « 2 forgotten »" grep -q '0 destroyed, 2 forgotten' "$work/migration-apply.log"
check "apply : plus aucun restapi_object dans l'état" test "$(jq '[.resources[] | select(.type == "restapi_object")] | length' "$mig/terraform.tfstate")" = 0
check "apply : aucune requête sortante" test "$(egress_since "$n")" = 0
check "apply : aucun appel à un faux service non plus" test "$(ncalls)" = "$n"

n=$(ncalls)
rc=0
mtf plan -out=after.plan >"$work/migration-after.log" 2>&1 || rc=$?
check "plan après migration : code 0, plus rien à oublier (rc=$rc)" test "$rc" = 0
no_forget_after() { ! grep -q 'to forget' "$work/migration-after.log"; }
check "plan après migration : aucun forget" no_forget_after
check "plan après migration : aucune requête sortante" test "$(egress_since "$n")" = 0

# Negative control: without the restapi stub, OpenTofu refuses to plan the GoDaddy state. This is
# why the stub stays until every state is migrated.
cp "$work/site-migration.tfstate.orig" "$mig/terraform.tfstate"
python3 - "$mig/providers.tf" <<'PY'
import re, sys
p = sys.argv[1]
s = open(p, encoding="utf-8").read()
s = re.sub(r'\n# Stub kept only.*\Z', '\n', s, flags=re.S)
s = re.sub(r'\n *# Migration only.*\n *restapi *= *\{[^}]*\}\n', '\n', s)
open(p, "w", encoding="utf-8").write(s)
PY
rc=0
mtf plan >"$work/migration-nostub.log" 2>&1 || rc=$?
check "témoin : sans le bouchon restapi, plan refusé (rc=$rc)" test "$rc" != 0
check "témoin : « Provider configuration not present »" grep -q 'Provider configuration not present' "$work/migration-nostub.log"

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
