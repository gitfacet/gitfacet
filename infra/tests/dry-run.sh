#!/usr/bin/env bash
# Infrastructure dry run: runs the real scripts and DNS/site-edge modules against the local mock
# services in mock-apis.py, with no secrets and no access to real accounts.
#
# Dependencies: python3, jq, curl, tofu (or TOFU=<path>).
# Steps 1 to 6: see docs/design/opus-infra-package.md §9.
# Step 6: dns and site-edge modules against mock Cloudflare (create, empty plan, update, destroy,
# rejections before any API call).
# Step 8: OpenTofu root validity (including envs/site) and default domains.
# Step 9: tests/e2e/smoke-site.sh against a local fake Python landing server (passing and failing
# cases, www redirect).
# Step 10: Cloudflare invariants of the workflows and scripts (no GoDaddy left).
# Step 11: migration of the envs/site state from Railway to Cloudflare Pages: the Railway project
# is forgotten (removed { destroy = false }), the landing service and custom domain are destroyed,
# the Pages project and domain are created and the apex CNAME moves to <project>.pages.dev.
# Step 7 (Postgres migrations): delegated to web/scripts/test-migrations.sh, owned by the web
# package (web/db/migrate.mjs, embedded in web/Dockerfile). Run if the script exists and
# DRY_RUN_SKIP_DOCKER != 1; skipped with a notice otherwise.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
tofu_bin=${TOFU:-tofu}
work=$(mktemp -d "${TMPDIR:-/tmp}/gf-dry-run.XXXXXX")
mock_pid=''

cleanup() {
  if [[ -n $mock_pid ]]; then kill "$mock_pid" 2>/dev/null || true; wait "$mock_pid" 2>/dev/null || true; fi
  if [[ ${KEEP:-0} != 1 ]]; then rm -rf "$work"; else echo "directory kept: $work"; fi
}
trap cleanup EXIT

for cmd in python3 jq curl "$tofu_bin"; do
  command -v "$cmd" >/dev/null || { echo "dry-run: $cmd not found" >&2; exit 2; }
done

# Scripts must neither mask nor write to $GITHUB_ENV during the dry run.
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
[[ -s $work/ready.json ]] || { echo "dry-run: mock services failed to start" >&2; exit 2; }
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
ko() { echo "FAIL   $*"; failed=$((failed + 1)); }
check() { # <label> <command…>: OK if command succeeds
  local label=$1
  shift
  if "$@"; then ok "$label"; else ko "$label"; fi
}
ncalls() { wc -l <"$calls" | tr -d ' '; }
since() { tail -n +"$(($1 + 1))" "$calls"; } # calls logged after line <n>
count_since() { # <n> <jq filter>
  since "$1" | jq -s "[.[] | select($2)] | length"
}

tfstate=$root/infra/bootstrap/create-tfstate-db.sh
pg_re='^PG_CONN_STR=postgres://tfstate:[0-9a-f]{48}@tfstate\.proxy\.rlwy\.test:54321/tfstate\?sslmode=require$'

# ---------------------------------------------------------------- 1. missing database
echo "== 1. create-tfstate-db.sh --print-only on empty workspace"
rc=0
out=$("$tfstate" --print-only 2>&1) || rc=$?
check "exit code 3 on missing database (rc=$rc)" test "$rc" = 3
check "message 'state database missing'" grep -q "state database missing: run the script without --print-only" <<<"$out"
check "no mutation under --print-only" test "$(count_since 0 '.kind == "mutation"')" = 0

# ---------------------------------------------------------------- 2. creation
echo "== 2. create-tfstate-db.sh --print (creation)"
n=$(ncalls)
first=$(TFSTATE_SKIP_WAIT=1 "$tfstate" --print 2>"$work/step2.err") || { cat "$work/step2.err" >&2; first=''; }
check "connection string matches expected format" grep -Eq "$pg_re" <<<"$first"
for op in ProjectCreate ServiceCreate VolumeCreate TcpProxyCreate ServiceInstanceDeployV2; do
  check "mutation $op sent" test "$(count_since "$n" ".operation == \"$op\"")" = 1
done

# ---------------------------------------------------------------- 3. idempotency
echo "== 3. second run"
n=$(ncalls)
second=$(TFSTATE_SKIP_WAIT=1 "$tfstate" --print 2>/dev/null) || second=''
check "no mutation on second run" test "$(count_since "$n" '.kind == "mutation"')" = 0
check "identical connection string" test "$first" = "$second"
third=$("$tfstate" --print-only --print 2>/dev/null) || third=''
check "--print-only returns the same connection string" test "$first" = "$third"

# ---------------------------------------------------------------- 4. IDs by name
echo "== 4. railway-ids.sh"
ids=$("$root/infra/scripts/railway-ids.sh" gitfacet-tfstate production postgres 2>&1) || ids=''
check "three IDs returned" test "$(grep -Ec '^RAILWAY_(PROJECT|ENVIRONMENT|SERVICE)_ID=[0-9a-f-]{36}$' <<<"$ids")" = 3
rc=0
"$root/infra/scripts/railway-ids.sh" gitfacet-tfstate production unknown >/dev/null 2>&1 || rc=$?
check "unknown name: exit code 4 (rc=$rc)" test "$rc" = 4

# ---------------------------------------------------------------- 5. Clerk OAuth client
echo "== 5. clerk-oauth-app-ensure.sh"
ensure=$root/infra/scripts/clerk-oauth-app-ensure.sh
export CLERK_API_KEY=dry-run REDIRECT_URI=http://127.0.0.1/callback
n=$(ncalls)
check "first run succeeds" env OAUTH_APPLICATION_ID=oa_dryrun "$ensure"
check "one PATCH on first run" test "$(count_since "$n" '.method == "PATCH"')" = 1
n=$(ncalls)
check "second run succeeds" env OAUTH_APPLICATION_ID=oa_dryrun "$ensure"
check "no PATCH on second run" test "$(count_since "$n" '.method == "PATCH"')" = 0
touch "$work/mock/clerk_ignore_pkce"
rc=0
OAUTH_APPLICATION_ID=oa_dryrun_ignore "$ensure" 2>/dev/null || rc=$?
rm -f "$work/mock/clerk_ignore_pkce"
check "PKCE ignored by Clerk detected: exit code 1 (rc=$rc)" test "$rc" = 1
rc=0
OAUTH_APPLICATION_ID=oa_dryrun_private "$ensure" 2>/dev/null || rc=$?
check "non-public client detected: exit code 1 (rc=$rc)" test "$rc" = 1

# ---------------------------------------------------------------- 6. dns module
echo "== 6. dns and site-edge modules against mock Cloudflare"
fx=$work/dns-fixture
mkdir -p "$fx"
sed "s#\"../../modules/#\"$root/infra/modules/#" "$root/infra/tests/dns-fixture/main.tf" >"$fx/main.tf"
cp "$root/infra/tests/dns-fixture/.terraform.lock.hcl" "$fx/"
export TF_VAR_cloudflare_api_url=$CLOUDFLARE_API_URL
tf() { "$tofu_bin" -chdir="$fx" "$@" -no-color >>"$work/tofu.log" 2>&1; }
cf_count() { # <n> <method> <path suffix regex>: Cloudflare calls logged after line <n>
  count_since "$1" ".service == \"cloudflare\" and .method == \"$2\" and (.path | test(\"$3\")) and ((.query // \"\") | test(\"dry_run=true\") | not)"
}
records() { # <TXT value> -> variable file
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
check "four records created (POST dns_records)" test "$(cf_count "$n" POST '/dns_records$')" = 4
check "CNAME on @ accepted, sent under zone name" test "$(since "$n" | jq -s '[.[] | select(.service == "cloudflare" and .method == "POST" and .body.type == "CNAME" and .body.name == "dryrun.test")] | length')" = 1
check "TXT unproxied, without surrounding quotes" test "$(since "$n" | jq -s '[.[] | select(.body.type == "TXT" and .body.proxied == false and .body.content == "railway-verify=v1" and .body.name == "_railway-verify.dryrun.test")] | length')" = 1
check "www: proxied AAAA 100::, automatic TTL" test "$(since "$n" | jq -s '[.[] | select(.body.type == "AAAA" and .body.content == "100::" and .body.proxied == true and .body.ttl == 1 and .body.name == "www.dryrun.test")] | length')" = 1
check "app: DNS only, TTL 300 preserved" test "$(since "$n" | jq -s '[.[] | select(.body.name == "app.dryrun.test" and .body.proxied == false and .body.ttl == 300)] | length')" = 1
check "redirect rule created (POST rulesets)" test "$(cf_count "$n" POST '/rulesets$')" = 1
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
check "rule: www -> https://<zone> with 301, path and query preserved" redirect_rule_ok
zone_settings_ok() {
  since "$n" | jq -se '[.[] | select(.service == "cloudflare" and .method == "PATCH" and (.path | test("/settings/")))]
    | map({key: (.path | split("/") | last), value: .body.value}) | from_entries
    == {"ssl": "strict", "always_use_https": "on", "min_tls_version": "1.2"}' >/dev/null
}
check "zone settings: strict SSL, always HTTPS, minimum TLS 1.2" zone_settings_ok
rc=0
tf plan -detailed-exitcode -var-file=records.tfvars.json || rc=$?
check "no-op plan: exit code 0 (rc=$rc)" test "$rc" = 0
records '"railway-verify=v2"'
n=$(ncalls)
check "tofu apply after value change (quoted TXT)" tf apply -auto-approve -var-file=records.tfvars.json
check "value change: single update" test "$(($(cf_count "$n" PUT '/dns_records/') + $(cf_count "$n" PATCH '/dns_records/')))" = 1
check "value change: no create or delete" test "$(($(cf_count "$n" POST '/dns_records') + $(cf_count "$n" DELETE '/dns_records/')))" = 0
check "TXT quotes stripped" test "$(since "$n" | jq -s '[.[] | select(.body.type == "TXT" and .body.content == "railway-verify=v2")] | length')" = 1
rc=0
tf plan -detailed-exitcode -var-file=records.tfvars.json || rc=$?
check "no-op plan after update: exit code 0 (rc=$rc)" test "$rc" = 0
n=$(ncalls)
check "tofu destroy" tf destroy -auto-approve -var-file=records.tfvars.json
check "destroy: four DELETE dns_records" test "$(cf_count "$n" DELETE '/dns_records/')" = 4
check "destroy: one DELETE rulesets" test "$(cf_count "$n" DELETE '/rulesets/')" = 1

check "empty workspace for rejections" tf workspace new rejections
jq -n '{records: {verify: {name: "_railway-verify", type: "TXT", data: "x", proxied: true}}}' >"$fx/txt-proxied.tfvars.json"
jq -n '{records: {short: {name: "x", type: "TXT", data: "y", ttl: 30}}}' >"$fx/ttl-30.tfvars.json"
jq -n '{zone_id: "not-a-zone-id", records: {a: {name: "a", type: "A", data: "192.0.2.1"}}}' >"$fx/bad-zone-id.tfvars.json"
for bad in txt-proxied ttl-30 bad-zone-id; do
  n=$(ncalls)
  rc=0
  tf plan -var-file="$bad.tfvars.json" || rc=$?
  check "$bad: plan rejected (rc=$rc)" test "$rc" != 0
  check "$bad: no call to Cloudflare" test "$(ncalls)" = "$n"
done
check "message 'TXT not proxiable' displayed" grep -q 'Cloudflare only proxies A, AAAA and CNAME records' "$work/tofu.log"
check "TTL error message displayed" grep -q 'Cloudflare requires ttl = 1 (automatic) or 60 <= ttl <= 86400' "$work/tofu.log"
unset TF_VAR_cloudflare_api_url

# ---------------------------------------------------------------- 0. curl portability
echo "== 0. curl script portability (no -H @<(...))"
no_proc_sub_headers() {
  ! grep -rn '@<(' "$root/infra/scripts" "$root/infra/bootstrap" "$root/tests/e2e/run-saas-tenants.sh"
}
check "no -H @<( in infra/ and run-saas-tenants.sh" no_proc_sub_headers
smoke_repo_path_valid() {
  ! grep -Fq 'SMOKE_REPO_PATH:-/}' "$root/tests/e2e/smoke-deployed.sh" &&
    python3 -c 'import re, sys; sys.exit(0 if re.search(r"^repo_path=\$\{SMOKE_REPO_PATH:-/[A-Za-z0-9._-]+/[A-Za-z0-9._-]+\.git\}$", open(sys.argv[1]).read(), re.M) else 1)' \
      "$root/tests/e2e/smoke-deployed.sh"
}
check "smoke-deployed.sh targets a <org>/<repo>.git path by default" smoke_repo_path_valid
infra_ci_plan_placeholders() {
  grep -Fq 'TF_VAR_ghcr_pull_username=' "$root/.github/workflows/infra-ci.yml" &&
    grep -Fq 'TF_VAR_ghcr_pull_token=' "$root/.github/workflows/infra-ci.yml"
}
check "infra-ci.yml sets plan-only placeholders for ghcr_pull" infra_ci_plan_placeholders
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
check "cd-site.yml: build, wrangler-action (pages deploy site/dist), then smoke-site.sh, no Railway left" cd_site_deploys_pages

# ---------------------------------------------------------------- 8. roots and domains
echo "== 8. OpenTofu root validity and domain split"
validate_root() { # <root>: init without remote state or repo writes, then validate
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
check "prod: default web_domain = app.gitfacet.com" prod_web_domain_is_app
site_domain_is_apex() {
  python3 - "$root/infra/envs/site/variables.tf" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'variable "site_domain" \{.*?default\s*=\s*"([^"]*)"', text, re.S)
sys.exit(0 if m and m.group(1) == "gitfacet.com" else 1)
PY
}
check "site: default site_domain = gitfacet.com (apex)" site_domain_is_apex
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
check "site: Pages (project + domain), apex CNAME proxied to .pages.dev, www AAAA 100::, no Railway TXT left" site_records_ok
site_no_restapi() {
  ! grep -rn 'restapi' "$root/infra/envs/site"
}
check "site: no restapi stub or block left (GoDaddy state already forgotten)" site_no_restapi
no_proxied_outside_site() {
  ! grep -rn 'proxied[[:space:]]*=[[:space:]]*true' "$root/infra/envs/oss-demo" "$root/infra/envs/staging" \
    "$root/infra/envs/prod" "$root/infra/modules/railway"
}
check "oss-demo, staging, prod: no proxied records (git push/clone > 100 MB)" no_proxied_outside_site

# ---------------------------------------------------------------- 9. offline smoke-site.sh
echo "== 9. tests/e2e/smoke-site.sh against local fake landing server"
cat >"$work/fake-site.py" <<'PY'
# Fake landing server: <mode> <port-file> [target]. Modes: ok, asset404, nocsp; redirect
# modes (what Cloudflare answers on www), towards <target>: redirect (301, path and query kept),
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
            self.send(404, b"missing", "text/plain")

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(PORT_FILE + ".tmp", "w") as f:
    f.write(str(srv.server_address[1]))
os.replace(PORT_FILE + ".tmp", PORT_FILE)
srv.serve_forever()
PY
start_fake() { # <mode> <port-file> [target]: start a fake server; pid in fake_pid, port in fake_port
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
smoke_site() { # <mode> [redirect-mode]: fake landing (+ fake www), then smoke-site.sh; returns its exit code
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
check "smoke-site.sh: compliant fake landing accepted" smoke_site ok
check "smoke-site.sh: local URL skips www redirect" grep -q 'SKIP   www redirect' "$work/smoke-site-ok.log"
rc=0
smoke_site asset404 || rc=$?
check "smoke-site.sh: 404 /_astro/ asset rejected, exit code 1 (rc=$rc)" test "$rc" = 1
check "smoke-site.sh: failure names the asset" grep -q '/_astro/index.abc123.css: status 404' "$work/smoke-site-asset404.log"
rc=0
smoke_site nocsp || rc=$?
check "smoke-site.sh: missing CSP rejected, exit code 1 (rc=$rc)" test "$rc" = 1
check "smoke-site.sh: failure names CSP" grep -q 'Content-Security-Policy missing' "$work/smoke-site-nocsp.log"
check "smoke-site.sh: 301 www redirect (path and query preserved) accepted" smoke_site ok redirect
check "smoke-site.sh: redirect verified on / and /healthz?smoke=1" \
  test "$(grep -c ': 301 -> http://127.0.0.1:' "$work/smoke-site-ok-redirect.log")" = 2
rc=0
smoke_site ok redirect302 || rc=$?
check "smoke-site.sh: 302 redirect rejected, exit code 1 (rc=$rc)" test "$rc" = 1
rc=0
smoke_site ok redirect-dropquery || rc=$?
check "smoke-site.sh: redirect dropping query string rejected, exit code 1 (rc=$rc)" test "$rc" = 1
# shellcheck disable=SC2016 # literal ${…} searched or evaluated in a child shell
smoke_site_defaults() {
  grep -Fxq 'base=${1:-https://gitfacet.com}' "$root/tests/e2e/smoke-site.sh" &&
    grep -Fq 'redirect_from=${SITE_REDIRECT_FROM-https://www.gitfacet.com}' "$root/tests/e2e/smoke-site.sh"
}
check "smoke-site.sh: default https://gitfacet.com, redirect from https://www.gitfacet.com" smoke_site_defaults

# ---------------------------------------------------------------- 10. Cloudflare invariants
echo "== 10. workflows and scripts: Cloudflare only, no GoDaddy left"
wf=$root/.github/workflows
no_godaddy_left() {
  [[ ! -e $root/infra/scripts/godaddy-clear-default-www.sh && ! -e $root/infra/scripts/godaddy-dns-audit.sh ]] &&
    ! grep -rniE 'godaddy' "$wf" "$root/infra/scripts" "$root/infra/modules" "$root/infra/tests/dns-fixture"
}
check "no GoDaddy references in workflows, scripts, modules, or test fixture" no_godaddy_left
# shellcheck disable=SC2016 # literal ${…} searched or evaluated in a child shell
cloudflare_env_ok() { # <workflow>: Cloudflare secret and var sourced from secrets.* and vars.*, equal counts
  local f=$1 tok zone any_tok any_zone
  tok=$(grep -c '^ *CLOUDFLARE_API_TOKEN: \${{ secrets\.CLOUDFLARE_API_TOKEN }}$' "$f" || true)
  zone=$(grep -c '^ *CLOUDFLARE_ZONE_ID: \${{ vars\.CLOUDFLARE_ZONE_ID }}$' "$f" || true)
  any_tok=$(grep -c 'CLOUDFLARE_API_TOKEN:' "$f" || true)
  any_zone=$(grep -c 'CLOUDFLARE_ZONE_ID:' "$f" || true)
  [[ $tok -ge 1 && $tok == "$zone" && $tok == "$any_tok" && $zone == "$any_zone" ]]
}
check "infra-ci.yml: CLOUDFLARE_API_TOKEN (secret) and CLOUDFLARE_ZONE_ID (var) on every tofu job" cloudflare_env_ok "$wf/infra-ci.yml"
check "cd-saas.yml: CLOUDFLARE_API_TOKEN (secret) and CLOUDFLARE_ZONE_ID (var) on every tofu job" cloudflare_env_ok "$wf/cd-saas.yml"
# shellcheck disable=SC2016 # literal ${…} searched or evaluated in a child shell
tofu_env_maps_cloudflare() {
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" CLOUDFLARE_API_TOKEN=tok-dry-run CLOUDFLARE_ZONE_ID=zone-dry-run \
    CLOUDFLARE_ACCOUNT_ID=account-dry-run GODADDY_API_TOKEN=must-not-be-used bash -c '
      source "$1"
      [[ $TF_VAR_cloudflare_api_token == tok-dry-run && $TF_VAR_cloudflare_zone_id == zone-dry-run &&
        $TF_VAR_cloudflare_account_id == account-dry-run && -z ${TF_VAR_godaddy_api_token:-} ]]
    ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh: CLOUDFLARE_API_TOKEN, CLOUDFLARE_ZONE_ID and CLOUDFLARE_ACCOUNT_ID mapped, GODADDY_API_TOKEN ignored" tofu_env_maps_cloudflare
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
check "infra-ci.yml: CLOUDFLARE_ACCOUNT_ID (variable) on the plan and apply-site jobs" infra_ci_account_id
cd_site_apex_default() {
  [[ $(grep -c 'SITE_PUBLIC_URL:-https://gitfacet.com}' "$wf/cd-site.yml") == 1 ]] &&
    ! grep -q 'SITE_PUBLIC_URL:-https://www\.' "$wf/cd-site.yml" &&
    ! grep -q 'railway-domain-status.sh\|SITE_RAILWAY_PROJECT_NAME' "$wf/cd-site.yml" &&
    grep -Fq "vars.SITE_PAGES_PROJECT_NAME || 'gitfacet-site'" "$wf/cd-site.yml"
}
check "cd-site.yml: default SITE_PUBLIC_URL https://gitfacet.com, default Pages project gitfacet-site" cd_site_apex_default
workflows_pinned() {
  local f
  for f in "$wf/infra-ci.yml" "$wf/cd-saas.yml" "$wf/cd-site.yml"; do
    ! grep -E '^\s*-?\s*uses:' "$f" | grep -vE 'uses: [^@]+@[0-9a-f]{40}( |$)' || return 1
    [[ $(grep -c 'uses: actions/checkout@' "$f") == $(grep -c 'persist-credentials: false' "$f") ]] || return 1
  done
}
check "infra-ci, cd-saas, cd-site: actions pinned to 40-char SHAs, persist-credentials: false" workflows_pinned
check "verify-public-export.sh: CLOUDFLARE_API_TOKEN forbidden in public export" \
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
echo "== 11. envs/site state migration: Railway -> Cloudflare Pages"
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
check "previous state: Railway-era Cloudflare records and edge applied (fake Cloudflare)" apply_before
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
check "init of envs/site copy (local backend)" init_mig

n=$(ncalls)
rc=0
mtf plan -refresh=false -out=migration.plan >"$work/migration-plan.log" 2>&1 || rc=$?
check "full plan of envs/site on Railway state: exit code 0 (rc=$rc)" test "$rc" = 0
mtf show -json migration.plan >"$work/migration-plan.json" 2>>"$work/tofu.log" || true
plan_actions() { # -> {address: actions joined by "+"}, every change except no-op
  jq -c '[.resource_changes[] | select(.change.actions != ["no-op"]) | {key: .address, value: (.change.actions | join("+"))}] | from_entries' \
    "$work/migration-plan.json"
}
check "plan: railway_project.this forgotten (forget), never destroyed" \
  test "$(plan_actions | jq -r '.["railway_project.this"]')" = forget
check "plan: Railway landing service and custom domain destroyed" \
  test "$(plan_actions | jq -c '[.["railway_service.landing"], .["railway_custom_domain.landing"]]')" = '["delete","delete"]'
check "plan: TXT _railway-verify destroyed" \
  test "$(plan_actions | jq -r '.["module.dns.cloudflare_dns_record.record[\"landing-verify\"]"]')" = delete
check "plan: Cloudflare Pages project and domain created" \
  test "$(plan_actions | jq -c '[.["cloudflare_pages_project.landing"], .["cloudflare_pages_domain.landing"]]')" = '["create","create"]'
check "plan: apex CNAME updated in place (neither recreated nor destroyed)" \
  test "$(plan_actions | jq -r '.["module.dns.cloudflare_dns_record.record[\"landing-route\"]"]')" = update
check "plan: nothing else changes (www and Cloudflare edge untouched)" \
  test "$(plan_actions | jq 'length')" = 7
check "plan: Pages project gitfacet-site, production branch main" jq -e \
  '[.resource_changes[] | select(.address == "cloudflare_pages_project.landing")][0].change.after
   | .name == "gitfacet-site" and .production_branch == "main" and .account_id == "'"$cf_account_id"'"' \
  "$work/migration-plan.json"
check "plan: Pages domain = gitfacet.com on project gitfacet-site" jq -e \
  '[.resource_changes[] | select(.address == "cloudflare_pages_domain.landing")][0].change.after
   | .name == "gitfacet.com" and .project_name == "gitfacet-site"' "$work/migration-plan.json"
check "plan: apex CNAME proxied to the Pages subdomain (known at apply)" jq -e \
  '[.resource_changes[] | select(.address == "module.dns.cloudflare_dns_record.record[\"landing-route\"]")][0]
   | .change.after.name == "gitfacet.com" and .change.after.type == "CNAME" and .change.after.proxied == true
     and .change.after.ttl == 1 and .change.after_unknown.content == true
     and .change.before.content == "ab12cd34.up.railway.app" and .change.before.proxied == false' \
  "$work/migration-plan.json"
check "plan: '3 to destroy, 1 to forget' reported" grep -q '3 to destroy, 1 to forget' "$work/migration-plan.log"
check "plan: no outgoing requests (neither real Railway nor real Cloudflare)" test "$(egress_since "$n")" = 0
check "plan: no calls to the fake Railway" test "$(railway_since "$n")" = 0

n=$(ncalls)
rc=0
mtf apply -auto-approve -refresh=false -target=railway_project.this -target=cloudflare_pages_project.landing \
  -target=cloudflare_pages_domain.landing -target=module.dns -target=module.edge \
  >"$work/migration-apply.log" 2>&1 || rc=$?
check "targeted apply (everything but the Railway destructions): exit code 0 (rc=$rc)" test "$rc" = 0
check "apply: '1 forgotten'" grep -q '1 destroyed, 1 forgotten' "$work/migration-apply.log"
check "apply: Pages project created (POST pages/projects)" jq -se \
  '[.[] | select(.service == "cloudflare" and .method == "POST" and (.path | endswith("/accounts/'"$cf_account_id"'/pages/projects")))]
   | length == 1 and .[0].body.name == "gitfacet-site" and .[0].body.production_branch == "main"' \
  < <(since "$n")
check "apply: domain gitfacet.com added to the project" test "$(count_since "$n" \
  '.service == "cloudflare" and .method == "POST" and (.path | endswith("/pages/projects/gitfacet-site/domains")) and .body.name == "gitfacet.com"')" = 1
check "apply: apex CNAME -> gitfacet-site.pages.dev, proxied" test "$(count_since "$n" \
  '.service == "cloudflare" and (.method == "PUT" or .method == "PATCH") and (.path | test("/zones/'"$site_zone_id"'/dns_records/"))
   and .body.content == "gitfacet-site.pages.dev" and .body.proxied == true')" = 1
check "apply: TXT _railway-verify deleted on Cloudflare" test "$(count_since "$n" \
  '.service == "cloudflare" and .method == "DELETE" and (.path | test("/zones/'"$site_zone_id"'/dns_records/"))')" = 1
check "apply: railway_project.this absent from state" \
  test "$(jq '[.resources[] | select(.type == "railway_project")] | length' "$mig/terraform.tfstate")" = 0
check "apply: no outgoing requests, no calls to the fake Railway" \
  test "$(egress_since "$n")/$(railway_since "$n")" = 0/0
check "apply: outputs pages_project_name and pages_subdomain" \
  test "$(mtf output -json | jq -r '[.pages_project_name.value, .pages_subdomain.value] | join(" ")')" \
  = 'gitfacet-site gitfacet-site.pages.dev'

n=$(ncalls)
rc=0
mtf plan -refresh=false -out=after.plan >"$work/migration-after.log" 2>&1 || rc=$?
mtf show -json after.plan >"$work/migration-after.json" 2>>"$work/tofu.log" || true
check "next plan: exit code 0 (rc=$rc)" test "$rc" = 0
check "next plan: only the two Railway destructions remain" jq -e \
  '[.resource_changes[] | select(.change.actions != ["no-op"]) | {key: .address, value: (.change.actions | join("+"))}] | from_entries
   == {"railway_service.landing": "delete", "railway_custom_domain.landing": "delete"}' "$work/migration-after.json"
rc=0
mtf plan -detailed-exitcode -target=cloudflare_pages_project.landing -target=cloudflare_pages_domain.landing \
  -target=module.dns -target=module.edge >"$work/migration-refresh.log" 2>&1 || rc=$?
check "plan with refresh against the fake Cloudflare (Pages, DNS, edge): no changes, exit code 0 (rc=$rc)" test "$rc" = 0
check "next plans: no outgoing requests" test "$(egress_since "$n")" = 0

# ---------------------------------------------------------------- 7. migrations
echo "== 7. Postgres migrations"
mig=$root/web/scripts/test-migrations.sh
if [[ ${DRY_RUN_SKIP_DOCKER:-0} == 1 ]]; then
  echo "SKIP   migrations (DRY_RUN_SKIP_DOCKER=1)"
elif [[ ! -f $mig ]]; then
  echo "SKIP   migrations: delegated to web/scripts/test-migrations.sh (web package), absent from this copy"
else
  check "web/scripts/test-migrations.sh" bash "$mig"
fi

echo
echo "dry-run: $passed OK, $failed FAIL"
if ((failed > 0)); then
  echo "--- tofu log (tail) ---"
  tail -n 60 "$work/tofu.log" 2>/dev/null || true
  exit 1
fi
