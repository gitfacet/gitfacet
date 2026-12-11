#!/usr/bin/env bash
# Infrastructure dry run: runs the real scripts and DNS/site-edge modules against the local mock
# services in mock-apis.py, with no secrets and no access to real accounts.
#
# Dependencies: python3, jq, curl, tofu (or TOFU=<path>).
# Steps 1 to 6: see docs/design/opus-infra-package.md §9.
# Step 6: dns and site-edge modules against mock Cloudflare (create, empty plan, update, destroy,
# rejections before any API call).
# Step 8: OpenTofu root validity and unified Railway web domain contract.
# Step 10: Cloudflare invariants of the workflows and scripts (no GoDaddy left).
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
  CLOUDFLARE_ZONE_ID TF_VAR_cloudflare_zone_id

# Step 6 uses the default zone of the dns-fixture root (dryrun.test).
python3 "$root/infra/tests/mock-apis.py" serve "$work/mock" "$work/ready.json" &
mock_pid=$!
for _ in $(seq 1 50); do [[ -s $work/ready.json ]] && break; sleep 0.1; done
[[ -s $work/ready.json ]] || { echo "dry-run: mock services failed to start" >&2; exit 2; }
calls=$work/mock/calls.jsonl

export RAILWAY_API_TOKEN=dry-run RAILWAY_WORKSPACE_ID=ws-dry-run
RAILWAY_GRAPHQL_ENDPOINT=$(jq -r .railway "$work/ready.json")
CLOUDFLARE_API_URL=$(jq -r .cloudflare "$work/ready.json")
CLERK_API_URL=$(jq -r .clerk "$work/ready.json")
export RAILWAY_GRAPHQL_ENDPOINT CLERK_API_URL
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

# ---------------------------------------------------------------- 6b. apex-bridge switch
echo "== 6b. apex-bridge switch: rehearsal, cutover and rollback against mock Cloudflare"
# The real root with a local state instead of the pg backend, on the mock zone dryrun.test.
ab=$work/apex-bridge
mkdir -p "$ab"
for f in main.tf variables.tf outputs.tf providers.tf .terraform.lock.hcl; do
  sed "s#\"../../modules/#\"$root/infra/modules/#" "$root/infra/envs/apex-bridge/$f" >"$ab/$f"
done
export TF_VAR_cloudflare_api_url=$CLOUDFLARE_API_URL TF_VAR_cloudflare_api_token=dry-run-token-0000000000000000000000000000 \
  TF_VAR_cloudflare_account_id=0123456789abcdef0123456789abcd01 \
  TF_VAR_cloudflare_zone_id=0123456789abcdef0123456789abcd02 TF_VAR_zone=dryrun.test \
  TF_VAR_apex_domain=dryrun.test
abt() { "$tofu_bin" -chdir="$ab" "$@" -no-color >>"$work/tofu.log" 2>&1; }
railway_target=$(sed -n '/variable "railway_target"/,/^}/s/^ *default *= *"\(.*\)"$/\1/p' "$root/infra/envs/apex-bridge/variables.tf")
pages_target=gitfacet-site.pages.dev
plan_counts() { # <apex_mode or ""> -> "add change destroy" of the plan from the current state
  local args=(-out=check.bin)
  [[ -n $1 ]] && args+=(-var "apex_mode=$1")
  abt plan "${args[@]}" || { echo "plan failed"; return; }
  "$tofu_bin" -chdir="$ab" show -json check.bin | jq -r '[.resource_changes[].change.actions]
    | "\(map(select(index("create"))) | length) \(map(select(. == ["update"])) | length) \(map(select(index("delete"))) | length)"'
}
apex_written() { # <n> <target>: the apex record was written once, proxied, to <target>
  test "$(since "$1" | jq -s --arg t "$2" '[.[] | select(.service == "cloudflare" and (.method == "POST" or .method == "PUT" or .method == "PATCH") and .body.type == "CNAME" and .body.name == "dryrun.test")]
    | length == 1 and .[0].body.content == $t and .[0].body.proxied == true')" = true
}
ssl_written() { # <n> <mode>
  test "$(since "$1" | jq -s --arg m "$2" '[.[] | select(.service == "cloudflare" and .method == "PATCH" and (.path | endswith("/settings/ssl")))] | length == 1 and .[0].body.value == $m')" = true
}
apex_and_ssl() { apex_written "$1" "$2" && ssl_written "$1" "$3"; } # <n> <target> <SSL mode>
no_drift() { # <apex_mode>: an empty plan, the TXT record still read back from the mock
  local rc=0
  abt plan -detailed-exitcode -var "apex_mode=$1" || rc=$?
  ((rc == 0)) && "$tofu_bin" -chdir="$ab" state list | grep -Fq 'module.dns.cloudflare_dns_record.record["landing-verify"]'
}
check "apex-bridge: tofu init" abt init -input=false -lockfile=readonly
# State before the switch, as the former site root left it: apex proxied to Pages, no TXT record.
n=$(ncalls)
check "seed: former site state applied" abt apply -auto-approve -var apex_mode=pages \
  -target=cloudflare_pages_domain.landing -target='module.dns.cloudflare_dns_record.record["landing-route"]' \
  -target='module.dns.cloudflare_dns_record.record["landing-www"]' -target=module.edge
check "seed: apex proxied to $pages_target, SSL strict" apex_and_ssl "$n" "$pages_target" strict
check "pull request plan (default apex_mode): 1 add, 2 change, 0 destroy" test "$(plan_counts '')" = "1 2 0"
check "rehearsal plan (pages): 1 add, 0 change, 0 destroy" test "$(plan_counts pages)" = "1 0 0"
n=$(ncalls)
check "rehearsal: apply pages" abt apply -auto-approve -var apex_mode=pages
check "rehearsal: TXT _railway-verify created, unproxied" test "$(since "$n" | jq -s '[.[] | select(.method == "POST" and .body.type == "TXT" and .body.name == "_railway-verify.dryrun.test" and .body.proxied == false and (.body.content | test("^railway-verify=[0-9a-f]{64}$")))] | length')" = 1
check "rehearsal: apex and zone settings untouched" test "$(since "$n" | jq -s '[.[] | select(.service == "cloudflare" and .method != "GET" and (.body.type // "") != "TXT")] | length')" = 0
check "rehearsal: no drift, TXT kept" no_drift pages
check "cutover plan (railway): 0 add, 2 change, 0 destroy" test "$(plan_counts railway)" = "0 2 0"
n=$(ncalls)
check "cutover: apply railway" abt apply -auto-approve -var apex_mode=railway
check "cutover: apex proxied to $railway_target, SSL full" apex_and_ssl "$n" "$railway_target" full
check "cutover: nothing created or deleted" test "$(($(cf_count "$n" POST '/dns_records$') + $(cf_count "$n" DELETE '/')))" = 0
check "cutover: no drift, TXT kept" no_drift railway
check "rollback plan (pages): 0 add, 2 change, 0 destroy" test "$(plan_counts pages)" = "0 2 0"
n=$(ncalls)
check "rollback: apply pages" abt apply -auto-approve -var apex_mode=pages
check "rollback: apex proxied to $pages_target, SSL strict" apex_and_ssl "$n" "$pages_target" strict
check "rollback: nothing created or deleted" test "$(($(cf_count "$n" POST '/dns_records$') + $(cf_count "$n" DELETE '/')))" = 0
check "rollback: no drift, TXT kept" no_drift pages
for bad in vercel Railway ''; do
  n=$(ncalls)
  rc=0
  abt apply -auto-approve -var "apex_mode=$bad" || rc=$?
  check "apex_mode='$bad' refused (rc=$rc), no write to Cloudflare" \
    test "$rc" != 0 -a "$(since "$n" | jq -s '[.[] | select(.method != "GET")] | length')" = 0
done
check "message 'apex_mode must be railway or pages' displayed" grep -q 'apex_mode must be railway or pages' "$work/tofu.log"
unset TF_VAR_cloudflare_api_url TF_VAR_cloudflare_api_token TF_VAR_cloudflare_account_id \
  TF_VAR_cloudflare_zone_id TF_VAR_zone TF_VAR_apex_domain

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
# ---------------------------------------------------------------- 8. roots and unified Railway web contract
echo "== 8. OpenTofu root validity and unified Railway web contract"
validate_root() {
  local r=$1 data
  data=$work/tfdata-$(basename "$r")
  TF_DATA_DIR=$data "$tofu_bin" -chdir="$root/$r" init -backend=false -input=false -lockfile=readonly -no-color >>"$work/tofu.log" 2>&1 &&
    TF_DATA_DIR=$data "$tofu_bin" -chdir="$root/$r" validate -no-color >>"$work/tofu.log" 2>&1
}
for r in infra/envs/oss-demo infra/envs/apex-bridge infra/envs/staging infra/envs/prod; do
  check "tofu validate $r" validate_root "$r"
done
prod_web_domain_is_canonical() {
  python3 - "$root/infra/envs/prod/variables.tf" <<'PY2'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'variable "web_domain" \{.*?default\s*=\s*"([^"]*)"', text, re.S)
sys.exit(0 if m and m.group(1) == "gitfacet.com" else 1)
PY2
}
check "prod: default web_domain = gitfacet.com" prod_web_domain_is_canonical
prod_domain_contract() {
  python3 - "$root/infra/envs/prod/main.tf" <<'PY2'
import sys
text = open(sys.argv[1], encoding="utf-8").read()
needles = [
    'module "edge"', 'canonical_host = var.web_domain',
    'merge(module.railway.dns_records, var.clerk_dns_records',
    '"web-www" = { name = "www", type = "AAAA", data = "100::", ttl = 1, proxied = true }',
    'APP_URL                           = "https://' + '$' + '{var.web_domain}"',
    'GITHUB_APP_SLUG                   = var.github_app.slug',
    'GITHUB_WEBHOOK_SECRET',
]
sys.exit(0 if all(n in text for n in needles) else 1)
PY2
}
check "prod: edge redirect, web-www placeholder, DNS merge, and web variables" prod_domain_contract
web_env_contracts() {
  python3 - "$root/infra/envs/staging/main.tf" "$root/infra/envs/prod/main.tf" "$root/infra/modules/railway/main.tf" <<'PY2'
import sys
staging, prod, railway = [open(p, encoding="utf-8").read() for p in sys.argv[1:]]
web_needles = [
    'APP_URL                           = "https://' + '$' + '{var.web_domain}"',
    'GITHUB_APP_SLUG                   = var.github_app.slug',
    'GITHUB_WEBHOOK_SECRET',
]
module_needles = ['GITHUB_STATE_SECRET', 'healthcheck_path           = "/api/health"']
sys.exit(0 if all(all(n in t for n in web_needles) for t in (staging, prod)) and all(n in railway for n in module_needles) else 1)
PY2
}
check "staging and prod: APP_URL, GitHub slug/webhook secret, state secret, healthcheck" web_env_contracts
prod_dns_only_contract() {
  grep -Fq 'module.railway.dns_records' "$root/infra/envs/prod/main.tf" &&
    grep -Fq 'var.clerk_dns_records' "$root/infra/envs/prod/main.tf" &&
    grep -Fq 'proxied = false' "$root/infra/envs/prod/variables.tf"
}
check "prod: Railway and Clerk records remain DNS only" prod_dns_only_contract
staging_oidc_issuer_is_dedicated() {
  python3 - "$root/infra/envs/staging/variables.tf" <<'PY2'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'variable "oidc_issuer" \{.*?default\s*=\s*"([^"]*)"', text, re.S)
sys.exit(0 if m and m.group(1) == "https://clerk.staging.gitfacet.com" else 1)
PY2
}
check "staging: default oidc_issuer = https://clerk.staging.gitfacet.com" staging_oidc_issuer_is_dedicated
clerk_dns_merge_everywhere() {
  for r in staging prod oss-demo; do
    grep -Fq 'var.clerk_dns_records' "$root/infra/envs/$r/main.tf" || return 1
    grep -Fq 'proxied = false' "$root/infra/envs/$r/variables.tf" || return 1
  done
}
check "staging, prod, oss-demo: merge var.clerk_dns_records (DNS only)" clerk_dns_merge_everywhere
# shellcheck disable=SC2016 # variables are evaluated inside the subshell
tofu_env_maps_clerk_vars() {
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" OIDC_ISSUER="https://clerk.staging.gitfacet.com" \
    CLERK_DNS_RECORDS='{"c":{"name":"clerk","type":"CNAME","data":"x"}}' bash -c '
      source "$1"
      [[ "$TF_VAR_oidc_issuer" == "https://clerk.staging.gitfacet.com" ]] &&
        jq -e ".c.name == \"clerk\"" <<<"$TF_VAR_clerk_dns_records" >/dev/null
    ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh: maps OIDC_ISSUER and CLERK_DNS_RECORDS" tofu_env_maps_clerk_vars
# The apex bridge must keep the addresses of the former site root (same state, in-place update),
# point the apex at Railway DNS only, and never modify or destroy the Pages rollback target.
apex_bridge_contract() {
  python3 - "$root/infra/envs/apex-bridge" <<'PY2'
import re, sys
d = sys.argv[1]
backend, main, variables = (open(f"{d}/{f}", encoding="utf-8").read() for f in ("backend.tf", "main.tf", "variables.tf"))
def default(name):
    m = re.search(r'variable "%s" \{.*?default\s*=\s*("[^"]*"|true|false)' % name, variables, re.S)
    return m and m.group(1).strip('"')
ok = (
    'schema_name = "site"' in backend
    and all(k in main for k in ('landing-route = {', 'landing-verify = {', 'landing-www = {',
                                'resource "cloudflare_pages_project" "landing"',
                                'resource "cloudflare_pages_domain" "landing"', 'module "edge"'))
    and 'data    = local.apex.target' in main and 'settings       = { ssl = local.apex.ssl }' in main
    and 'name = "_railway-verify"' in main
    and main.count('prevent_destroy = true') == 2 and main.count('ignore_changes  = all') == 2
    and default("railway_target").endswith(".up.railway.app") and default("apex_mode") == "railway"
    and re.fullmatch(r"railway-verify=[0-9a-f]{64}", default("railway_verification") or "")
)
sys.exit(0 if ok else 1)
PY2
}
check "apex-bridge: site state addresses, Railway apex by default, Pages kept as rollback" apex_bridge_contract

# ---------------------------------------------------------------- 10. Cloudflare invariants
echo "== 10. workflows and scripts: Cloudflare only, no GoDaddy left"
wf=$root/.github/workflows
no_godaddy_left() {
  [[ ! -e $root/infra/scripts/godaddy-clear-default-www.sh && ! -e $root/infra/scripts/godaddy-dns-audit.sh ]] &&
    ! grep -rniE 'godaddy' "$wf" "$root/infra/scripts" "$root/infra/modules" "$root/infra/tests/dns-fixture"
}
check "no GoDaddy references in workflows, scripts, modules, or test fixture" no_godaddy_left
# shellcheck disable=SC2016 # literal workflow expressions are matched by grep
cloudflare_env_ok() {
  local f=$1 tok zone any_tok any_zone
  tok=$(grep -c '^ *CLOUDFLARE_API_TOKEN: \${{ secrets\.CLOUDFLARE_API_TOKEN }}$' "$f" || true)
  zone=$(grep -c '^ *CLOUDFLARE_ZONE_ID: \${{ vars\.CLOUDFLARE_ZONE_ID }}$' "$f" || true)
  any_tok=$(grep -c 'CLOUDFLARE_API_TOKEN:' "$f" || true)
  any_zone=$(grep -c 'CLOUDFLARE_ZONE_ID:' "$f" || true)
  [[ $tok -ge 1 && $tok == "$zone" && $tok == "$any_tok" && $zone == "$any_zone" ]]
}
check "infra-ci.yml: Cloudflare token and zone on every tofu job" cloudflare_env_ok "$wf/infra-ci.yml"
check "cd-saas.yml: Cloudflare token and zone on every tofu job" cloudflare_env_ok "$wf/cd-saas.yml"
# shellcheck disable=SC2016 # literal workflow expressions are evaluated in the child shell
tofu_env_maps_github_app() {
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" GITHUB_APP_ID=id GITHUB_APP_SLUG=slug \
    GITHUB_APP_PRIVATE_KEY=key GITHUB_APP_WEBHOOK_SECRET=hook GITHUB_APP_CLIENT_ID=client \
    GITHUB_APP_CLIENT_SECRET=secret bash -c '
      source "$1"
      jq -e ".id == \"id\" and .slug == \"slug\" and .webhook_secret == \"hook\"" <<<"$TF_VAR_github_app" >/dev/null
    ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh: GitHub App slug included in TF_VAR_github_app" tofu_env_maps_github_app
workflows_pinned() {
  local f
  for f in "$wf/infra-ci.yml" "$wf/cd-saas.yml"; do
    ! grep -E '^\s*-?\s*uses:' "$f" | grep -vE 'uses: [^@]+@[0-9a-f]{40}( |$)' || return 1
    [[ $(grep -c 'uses: actions/checkout@' "$f") == $(grep -c 'persist-credentials: false' "$f") ]] || return 1
  done
}
check "infra-ci and cd-saas: actions pinned to 40-char SHAs, persist-credentials: false" workflows_pinned
check "infra-ci.yml: plan matrix has oss-demo, apex-bridge, staging, prod" \
  grep -Fq 'root: [oss-demo, apex-bridge, staging, prod]' "$wf/infra-ci.yml"
apex_bridge_apply_main_only() {
  grep -Fq 'options: [none, oss-demo, apex-bridge]' "$wf/infra-ci.yml" &&
    grep -Fq "if: github.event_name == 'workflow_dispatch' && inputs.apply == 'apex-bridge' && github.ref == 'refs/heads/main'" "$wf/infra-ci.yml"
}
# shellcheck disable=SC2016 # literal GitHub expression
apex_mode_dispatch_only() { # choice input defaulting to railway, read by the apply job only
  grep -Fq 'options: [railway, pages]' "$wf/infra-ci.yml" &&
    test "$(grep -c 'inputs.apex_mode' "$wf/infra-ci.yml")" = 1 &&
    grep -Fq 'TF_VAR_apex_mode: ${{ inputs.apex_mode }}' "$wf/infra-ci.yml" &&
    grep -A4 '^      apex_mode:$' "$wf/infra-ci.yml" | grep -Fxq '        default: railway'
}
check "infra-ci.yml: apex-bridge applied by manual dispatch on main only" apex_bridge_apply_main_only
check "infra-ci.yml: apex_mode dispatch input (default railway) read by apply-apex-bridge only" apex_mode_dispatch_only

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
