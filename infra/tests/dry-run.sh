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
# Step 17c: break-glass-redeploy.sh against a fake tofu and the Railway mock.
# Step 19: railway-inventory.sh against the mock, and infra-ci.yml inventory gating.
# Step 20: the frozen oss-demo root remains covered by offline plans.
# Step 21: modules/railway domain switch (existing roots unchanged), stress root, teardown guard,
# stress OIDC service, remote.sh seed/signing and stress.yml invariants.
# Step 7 (Postgres migrations): delegated to web/scripts/test-migrations.sh, owned by the web
# package (web/db/migrate.mjs, embedded in web/Dockerfile). Run if the script exists and
# DRY_RUN_SKIP_DOCKER != 1; skipped with a notice otherwise.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)

# Run the independent portions in isolated workers. Each worker has its own mock services,
# temporary tree, OpenTofu data directory and plugin cache. A worker crash is propagated by the
# parent instead of being hidden by a successful last command.
if [[ ${DRY_RUN_WORKER:-0} != 1 && -z ${DRY_RUN_GROUP:-} ]]; then
  parallel_root=$(mktemp -d "${TMPDIR:-/tmp}/gf-dry-run-parallel.XXXXXX")
  parallel_rc=0
  parallel_passed=0
  parallel_failed=0
  parallel_pids=()
  parallel_names=(A1 A2 A3 A4 B1a B1b B2 B3 B4 B5 C)
  parallel_cache=${TF_PLUGIN_CACHE_DIR:-$parallel_root/plugin-cache}
  mkdir -p "$parallel_cache"
  if [[ ${DRY_RUN_CACHE_WARMED:-0} != 1 || -z ${TF_PLUGIN_CACHE_DIR:-} ]] && command -v "${TOFU:-tofu}" >/dev/null 2>&1; then
    # Warm every provider used by the dry-run roots once serially before spawning workers,
    # avoiding OpenTofu's non-atomic concurrent writes into the shared plugin cache.
    for parallel_warm_root in infra/envs/oss-demo infra/envs/apex-bridge infra/envs/staging infra/envs/prod infra/envs/stress \
      infra/tests/dns-fixture infra/tests/railway-fixture; do
      TF_PLUGIN_CACHE_DIR="$parallel_cache" TF_DATA_DIR="$parallel_root/warm-${parallel_warm_root//\//-}" \
        "${TOFU:-tofu}" -chdir="$root/$parallel_warm_root" init -backend=false -input=false -lockfile=readonly -no-color >/dev/null
    done
  fi
  # shellcheck disable=SC2329 # invoked by EXIT trap
  cleanup_parallel() {
    if [[ ${KEEP:-0} != 1 ]]; then rm -rf "$parallel_root"; else echo "directory kept: $parallel_root"; fi
  }
  trap cleanup_parallel EXIT
  for parallel_group in "${parallel_names[@]}"; do
    (
      worker_start=$(date +%s)
      worker_rc=0
      DRY_RUN_WORKER=1 DRY_RUN_GROUP=$parallel_group TF_PLUGIN_CACHE_DIR="$parallel_cache" \
        bash "$0" >"$parallel_root/$parallel_group.log" 2>&1 || worker_rc=$?
      printf '%s\n' "$(( $(date +%s) - worker_start ))" >"$parallel_root/$parallel_group.elapsed"
      exit "$worker_rc"
    ) &
    parallel_pids+=("$!")
  done
  for parallel_i in "${!parallel_pids[@]}"; do
    parallel_rc_i=0
    wait "${parallel_pids[$parallel_i]}" || parallel_rc_i=$?
    parallel_elapsed=$(cat "$parallel_root/${parallel_names[$parallel_i]}.elapsed" 2>/dev/null || echo '?')
    printf '\n===== dry-run worker %s (rc=%s, elapsed=%ss) =====\n' \
      "${parallel_names[$parallel_i]}" "$parallel_rc_i" "$parallel_elapsed"
    cat "$parallel_root/${parallel_names[$parallel_i]}.log"
    parallel_summary_count=$(grep -Ec '^dry-run: [0-9]+ OK, [0-9]+ FAIL$' \
      "$parallel_root/${parallel_names[$parallel_i]}.log" || true)
    if [[ $parallel_summary_count == 1 ]] && read -r parallel_worker_passed parallel_worker_failed < <(
      sed -n 's/^dry-run: \([0-9][0-9]*\) OK, \([0-9][0-9]*\) FAIL$/\1 \2/p' \
        "$parallel_root/${parallel_names[$parallel_i]}.log"
    ); then
      parallel_passed=$((parallel_passed + parallel_worker_passed))
      parallel_failed=$((parallel_failed + parallel_worker_failed))
    else
      parallel_rc=1
      parallel_failed=$((parallel_failed + 1))
      printf 'FAIL   worker %s: missing or malformed dry-run summary\n' "${parallel_names[$parallel_i]}"
    fi
    ((parallel_rc_i == 0)) || parallel_rc=1
  done
  echo
  echo "dry-run: $parallel_passed OK, $parallel_failed FAIL"
  ((parallel_failed == 0)) || parallel_rc=1
  exit "$parallel_rc"
fi
dry_run_group=${DRY_RUN_GROUP:-A1}
tofu_bin=${TOFU:-tofu}
work=$(mktemp -d "${TMPDIR:-/tmp}/gf-dry-run.XXXXXX")
mock_pid=''
pg_name=''
iss_pid=''
bad_pid=''

cleanup() {
  if [[ -n $pg_name ]]; then docker rm -f "$pg_name" >/dev/null 2>&1 || true; fi
  if [[ -n $iss_pid ]]; then kill "$iss_pid" 2>/dev/null || true; wait "$iss_pid" 2>/dev/null || true; fi
  if [[ -n $bad_pid ]]; then kill "$bad_pid" 2>/dev/null || true; wait "$bad_pid" 2>/dev/null || true; fi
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

# Step 6 uses the default zone of the dns-fixture root (dryrun.test). Migrations are fully
# self-contained and do not need the mock HTTP services.
if [[ $dry_run_group != C ]]; then
  python3 "$root/infra/tests/mock-apis.py" serve "$work/mock" "$work/ready.json" &
  mock_pid=$!
  for _ in $(seq 1 50); do [[ -s $work/ready.json ]] && break; sleep 0.1; done
  [[ -s $work/ready.json ]] || { echo "dry-run: mock services failed to start" >&2; exit 2; }
fi
calls=$work/mock/calls.jsonl

export RAILWAY_API_TOKEN=dry-run RAILWAY_WORKSPACE_ID=ws-dry-run
if [[ $dry_run_group == C ]]; then
  RAILWAY_GRAPHQL_ENDPOINT=http://127.0.0.1:1/graphql
  CLOUDFLARE_API_URL=http://127.0.0.1:1
else
  RAILWAY_GRAPHQL_ENDPOINT=$(jq -r .railway "$work/ready.json")
  CLOUDFLARE_API_URL=$(jq -r .cloudflare "$work/ready.json")
fi
export RAILWAY_GRAPHQL_ENDPOINT
passed=0 failed=0
ok() { echo "OK     $*"; passed=$((passed + 1)); }
ko() { echo "FAIL   $*"; failed=$((failed + 1)); }
check() { # <label> <command…>: OK if command succeeds
  local label=$1
  shift
  if "$@"; then ok "$label"; else ko "$label"; fi
}
str_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum | cut -d' ' -f1
  else
    shasum -a 256 | cut -d' ' -f1
  fi
}
plan_text_omits() { # <directory> <plan file> <canary>
  local dir=$1 plan=$2 canary=$3 rc=0
  "$tofu_bin" -chdir="$dir" show -no-color "$plan" >"$work/plan-show.txt" 2>>"$work/tofu.log" || rc=$?
  ((rc == 0)) && [[ -s "$work/plan-show.txt" ]] && ! grep -Fq "$canary" "$work/plan-show.txt"
}
ncalls() { wc -l <"$calls" | tr -d ' '; }
since() { tail -n +"$(($1 + 1))" "$calls"; } # calls logged after line <n>
count_since() { # <n> <jq filter>
  since "$1" | jq -s "[.[] | select($2)] | length"
}

tfstate=$root/infra/bootstrap/create-tfstate-db.sh
pg_re='^PG_CONN_STR=postgres://tfstate:[0-9a-f]{48}@tfstate\.proxy\.rlwy\.test:54321/tfstate\?sslmode=require$'

if [[ $dry_run_group == A1 ]]; then

# ---------------------------------------------------------------- 1. missing database
echo "== 1. create-tfstate-db.sh --print-only on empty workspace"
rc=0
out=$("$tfstate" --print-only 2>&1) || rc=$?
check "exit code 3 on missing database (rc=$rc)" test "$rc" = 3
check "message 'state database missing'" grep -q "state database missing: run the script without --print-only" <<<"$out"
check "no mutation under --print-only" test "$(count_since 0 '.kind == "mutation"')" = 0

# ---------------------------------------------------------------- 2. creation
echo "== 2. create-tfstate-db.sh --print (creation)"
# Stand-in psql: records each call and answers at once (waits are counted, never slept).
psql_stub=$work/psql-stub
printf '#!/usr/bin/env bash\necho called >>"%s.calls"\nexit 0\n' "$psql_stub" >"$psql_stub"
chmod +x "$psql_stub"
n=$(ncalls)
rm -f "$psql_stub.calls"
first=$(TFSTATE_PSQL=$psql_stub "$tfstate" --print 2>"$work/step2.err") || { cat "$work/step2.err" >&2; first=''; }
check "connection string matches expected format" grep -Eq "$pg_re" <<<"$first"
check "creation run waits for the new database (one psql call)" test "$(wc -l <"$psql_stub.calls" 2>/dev/null || echo 0)" -eq 1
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
# Waiting for the database (psql select 1) happens only when this run created something: routine
# deploys need no psql on the runner, and a missing psql fails at once instead of after 5 minutes.
tfstate_no_wait() {
  rm -f "$psql_stub.calls"
  TFSTATE_PSQL=$psql_stub "$tfstate" >/dev/null 2>&1 && [[ ! -e $psql_stub.calls ]]
}
check "existing database: no psql wait" tfstate_no_wait
tfstate_forced_wait() {
  rm -f "$psql_stub.calls"
  TFSTATE_WAIT=1 TFSTATE_PSQL=$psql_stub "$tfstate" >/dev/null 2>&1 && [[ $(wc -l <"$psql_stub.calls") -eq 1 ]]
}
check "TFSTATE_WAIT=1: waits with psql" tfstate_forced_wait
tfstate_missing_psql() {
  local rc=0 start=$SECONDS
  TFSTATE_WAIT=1 TFSTATE_PSQL=$work/no-such-psql TFSTATE_DOCKER=$work/no-such-docker "$tfstate" >/dev/null 2>"$work/psql.err" || rc=$?
  [[ $rc == 6 ]] && ((SECONDS - start < 30)) && grep -Fq "needed to wait for the newly created state database" "$work/psql.err" &&
    ! grep -Fq TFSTATE_SKIP_WAIT "$work/psql.err"
}
check "wait needed without psql: exit 6 at once, reason named" tfstate_missing_psql

# ---------------------------------------------------------------- 3b. readiness probe
echo "== 3b. create-tfstate-db.sh readiness probe (psql, docker fallback, last error)"
probe_bin=$work/probe-bin
mkdir -p "$probe_bin"
cat >"$probe_bin/psql-ok" <<'SH'
#!/usr/bin/env bash
printf 'psql %s\n' "$*" >>"$PROBE_LOG"; printf '%s %s\n' "$PGHOST:$PGPORT" "$PGPASSWORD" >"$PROBE_LOG.env"; echo 1
SH
cat >"$probe_bin/psql-refused" <<'SH'
#!/usr/bin/env bash
echo 'psql: error: connection to server failed: Connection refused' >&2; exit 2
SH
cat >"$probe_bin/docker" <<'SH'
#!/usr/bin/env bash
printf 'docker %s\n' "$*" >>"$PROBE_LOG"; printf '%s %s\n' "$PGHOST:$PGPORT" "$PGPASSWORD" >"$PROBE_LOG.env"; echo 1
SH
chmod +x "$probe_bin"/*
export PROBE_LOG=$work/probe.log
expected_password=${first#PG_CONN_STR=postgres://tfstate:}
expected_password=${expected_password%%@*}
expected_env="tfstate.proxy.rlwy.test:54321 $expected_password"
not_in_file() { ! grep -qF -- "$1" "$2"; }
: >"$PROBE_LOG"
out=$(TFSTATE_WAIT=1 TFSTATE_PSQL="$probe_bin/psql-ok" TFSTATE_DOCKER="$probe_bin/docker" "$tfstate" --print 2>/dev/null) || out=''
check "psql installed: probed with psql, docker unused" test "$(cat "$PROBE_LOG")" = "psql -tAc select 1"
check "psql installed: password kept off the psql command line" not_in_file "$expected_password" "$PROBE_LOG"
check "psql installed: host, port and password passed through PG* variables" test "$(cat "$PROBE_LOG.env")" = "$expected_env"
check "psql installed: connection string printed" test "$out" = "$first"
: >"$PROBE_LOG"
out=$(TFSTATE_WAIT=1 TFSTATE_PSQL=gf-dry-run-no-psql TFSTATE_DOCKER="$probe_bin/docker" "$tfstate" --print 2>/dev/null) || out=''
check "psql missing: probed through a digest-pinned postgres client container" \
  grep -Eq '^docker run --rm (-e PG[A-Z_]+ )+--entrypoint psql postgres:17-alpine@sha256:[0-9a-f]{64} -tAc select 1$' "$PROBE_LOG"
check "psql missing: password kept off the docker command line" not_in_file "$expected_password" "$PROBE_LOG"
check "psql missing: container receives host, port and password" test "$(cat "$PROBE_LOG.env")" = "$expected_env"
check "psql missing: connection string printed" test "$out" = "$first"
rc=0
out=$(TFSTATE_WAIT=1 TFSTATE_PSQL=gf-dry-run-no-psql TFSTATE_DOCKER=gf-dry-run-no-docker "$tfstate" --print 2>&1) || rc=$?
check "no psql and no docker: immediate exit 6 (rc=$rc)" test "$rc" = 6
check "no psql and no docker: message names what to install" grep -q 'needed to wait for the newly created state database (install postgresql-client or docker' <<<"$out"
rc=0
out=$(TFSTATE_WAIT=1 TFSTATE_PSQL="$probe_bin/psql-refused" TFSTATE_WAIT_SECONDS=0 TFSTATE_WAIT_INTERVAL=1 "$tfstate" --print 2>&1) || rc=$?
check "database unreachable: exit 5 after the wait (rc=$rc)" test "$rc" = 5
check "database unreachable: last psql error shown" grep -q 'last error: psql: error: .*Connection refused' <<<"$out"
unset PROBE_LOG

# ---------------------------------------------------------------- 4. IDs by name
echo "== 4. railway-ids.sh"
ids=$("$root/infra/scripts/railway-ids.sh" gitfacet-tfstate production postgres 2>&1) || ids=''
check "three IDs returned" test "$(grep -Ec '^RAILWAY_(PROJECT|ENVIRONMENT|SERVICE)_ID=[0-9a-f-]{36}$' <<<"$ids")" = 3
rc=0
"$root/infra/scripts/railway-ids.sh" gitfacet-tfstate production unknown >/dev/null 2>&1 || rc=$?
check "unknown name: exit code 4 (rc=$rc)" test "$rc" = 4

fi

if [[ $dry_run_group == A2 ]]; then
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

fi

if [[ $dry_run_group == B* ]]; then
# ---------------------------------------------------------------- 6b. apex-bridge switch
echo "== 6b. apex-bridge switch: production without and with state, cutover, rollback, guard"
# The real root with a local state instead of the pg backend, on the mock zone dryrun.test. The
# production state is a local file: absent first, then holding a web_domain output. Every plan and
# apply takes its position and production from infra/scripts/apex-position.sh --export, as
# infra-ci.yml does. The pg backend itself is covered at the end of this step (Docker).
ab=$work/apex-bridge
mkdir -p "$ab"
for f in main.tf variables.tf outputs.tf providers.tf .terraform.lock.hcl; do
  sed "s#\"../../modules/#\"$root/infra/modules/#" "$root/infra/envs/apex-bridge/$f" >"$ab/$f"
done
prod_state=$work/prod.tfstate
export TF_VAR_cloudflare_api_url=$CLOUDFLARE_API_URL TF_VAR_cloudflare_api_token=dry-run-token-0000000000000000000000000000 \
  TF_VAR_cloudflare_account_id=0123456789abcdef0123456789abcd01 \
  TF_VAR_cloudflare_zone_id=0123456789abcdef0123456789abcd02 TF_VAR_zone=dryrun.test \
  TF_VAR_apex_domain=dryrun.test APEX_DOMAIN=dryrun.test
abt() { "$tofu_bin" -chdir="$ab" "$@" -no-color >>"$work/tofu.log" 2>&1; }
pages_target=gitfacet-site.pages.dev
railway_target=web1234.up.railway.app
verify_value=railway-verify=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
web_domain_json() { # [target] [verification value] [domain]
  jq -cn --arg t "${1-$railway_target}" --arg v "${2-$verify_value}" --arg d "${3-dryrun.test}" \
    '{domain: $d, cname_target: $t, verification_name: "_railway-verify", verification_value: $v}'
}
write_prod_state() { # [web_domain JSON | none]: production applied, as infra/envs/prod writes it
  invalidate_plan_cache 2>/dev/null || true
  local web=${1:-$(web_domain_json)}
  jq -n --argjson web "$( [[ $web == none ]] && echo null || echo "$web")" '{version: 4, terraform_version: "1.13.0",
    serial: 1, lineage: "dry-run-prod", resources: [], outputs: (if $web == null then {} else {web_domain: {value: $web,
      type: ["object", {domain: "string", cname_target: "string", verification_name: "string", verification_value: "string"}]}} end)}' >"$prod_state"
}
local_src() { printf '{"backend": "local", "config": {"path": "%s"}}' "$1"; }
position() { # [--export]: apex-position.sh on the local states, REQUESTED_APEX_MODE from the caller
  local requested=${REQUESTED_APEX_MODE:-keep} apex_dom=${APEX_DOMAIN:-gitfacet.com} args="$*" state_key key cache_file output rc
  mkdir -p "$work/pos-cache"
  state_key=$(printf '%s\n%s\n%s\n%s\n%s\n' \
    "$(cksum "$ab/terraform.tfstate" 2>/dev/null || echo none)" \
    "$(cksum "$prod_state" 2>/dev/null || echo none)" "$requested" "$apex_dom" "$args")
  key=$(printf '%s' "$state_key" | str_sha256)
  cache_file=$work/pos-cache/$key
  if [[ -s $cache_file ]]; then
    cat "$cache_file"
    return 0
  fi
  output=$(APEX_STATE_JSON=$(local_src "$ab/terraform.tfstate") PROD_STATE_JSON=$(local_src "$prod_state") \
    TOFU=$tofu_bin bash "$root/infra/scripts/apex-position.sh" "$@" 2>>"$work/tofu.log") || rc=$?
  if (( ${rc:-0} != 0 )); then
    return "${rc:-1}"
  fi
  printf '%s\n' "$output" >"$cache_file"
  printf '%s\n' "$output"
}
pos_line() { position | sed -n "s/^$1=//p"; } # <key>
adopt() { # <requested mode>: TF_VAR_* as infra-ci.yml sets them
  local exports
  exports=$(REQUESTED_APEX_MODE=$1 position --export) || return 1
  eval "$exports"
}
plan_cache_key() {
  local mode=$1
  printf '%s|%s|%s|%s|%s\n' \
    "$mode" \
    "${TF_VAR_apex_domain:-}" \
    "$(writes_since 0 | wc -l | tr -d ' ')" \
    "$(cksum "$prod_state" 2>/dev/null || echo none)" \
    "$(cksum "$ab/terraform.tfstate" 2>/dev/null || echo none)"
}
invalidate_plan_cache() { rm -f "$ab/check.bin" "$ab/check.json" "$ab/check.key" "$work/guard-plan.json"; }
plan_json() { # <requested mode> -> plan JSON on stdout (empty if the plan fails)
  local mode=$1 key
  key=$(plan_cache_key "$mode")
  if [[ -f $ab/check.key && -s $ab/check.bin && -s $ab/check.json && $(cat "$ab/check.key") == "$key" ]]; then
    cat "$ab/check.json"
    return
  fi
  rm -f "$ab/check.bin" "$ab/check.json" "$ab/check.key"
  adopt "$mode" && abt plan -out=check.bin && \
    "$tofu_bin" -chdir="$ab" show -json check.bin >"$ab/check.json" && \
    printf '%s\n' "$key" >"$ab/check.key" && \
    cat "$ab/check.json"
}
plan_counts() { # <requested mode> -> "add change destroy"
  plan_json "$1" | jq -r '[.resource_changes[].change.actions]
    | "\(map(select(index("create"))) | length) \(map(select(. == ["update"])) | length) \(map(select(index("delete") or index("forget"))) | length)"'
}
apply_mode() { # <requested mode>: apply the already guarded plan when one is available
  local mode=$1 key rc=0 before_writes before_prod before_apex after_writes after_prod after_apex
  before_writes=$(writes_since 0 | wc -l | tr -d ' ')
  before_prod=$(cksum "$prod_state" 2>/dev/null || echo none)
  before_apex=$(cksum "$ab/terraform.tfstate" 2>/dev/null || echo none)
  key=$(plan_cache_key "$mode")
  if [[ -f $ab/check.key && -s $ab/check.bin && $(cat "$ab/check.key") == "$key" ]]; then
    { adopt "$mode" && "$tofu_bin" -chdir="$ab" apply -auto-approve -no-color check.bin >>"$work/tofu.log" 2>&1; } || rc=$?
  else
    { adopt "$mode" && abt apply -auto-approve; } || rc=$?
  fi
  after_writes=$(writes_since 0 | wc -l | tr -d ' ')
  after_prod=$(cksum "$prod_state" 2>/dev/null || echo none)
  after_apex=$(cksum "$ab/terraform.tfstate" 2>/dev/null || echo none)
  if ((rc == 0)) || [[ $before_writes != "$after_writes" || $before_prod != "$after_prod" || $before_apex != "$after_apex" ]]; then
    invalidate_plan_cache
  fi
  return "$rc"
} # <requested mode>
guard() { bash "$root/infra/scripts/apex-plan-guard.sh" "$1" >>"$work/tofu.log" 2>&1; }
guard_accepts() { # <requested mode>: the real plan passes infra/scripts/apex-plan-guard.sh
  plan_json "$1" >"$work/guard-plan.json" && guard "$work/guard-plan.json"
}
guard_refuses_plan() { # <requested mode>: the real plan succeeds and the guard refuses it
  local rc=0
  invalidate_plan_cache
  { plan_json "$1" >"$work/guard-plan.json" && test -s "$work/guard-plan.json" && ! guard "$work/guard-plan.json"; } || rc=$?
  invalidate_plan_cache
  return "$rc"
}
writes_since() { # <n>: Cloudflare writes after line <n>, as "METHOD path-tail type content proxied value"
  since "$1" | jq -r 'select(.service == "cloudflare" and .method != "GET" and ((.query // "") | tostring | contains("dry_run") | not))
    | "\(.method) \(.path | sub(".*/zones/[0-9a-f]+/"; "")) \(.body.type // "-") \(.body.content // "-") \(if .body.proxied == null then "-" else .body.proxied end) \(.body.value // "-")"'
}
only_apex_written() { # <n> <target>: exactly one write, the apex record, proxied, to <target>
  local w
  w=$(writes_since "$1")
  [[ $(wc -l <<<"$w" | tr -d ' ') == 1 && $w =~ ^(PUT|PATCH)\ dns_records/[0-9a-f]+\ CNAME\ $2\ true\ -$ ]]
}
no_drift() { invalidate_plan_cache; adopt "$1" && abt plan -detailed-exitcode; } # <requested mode>: an empty plan
refused_no_write() { # <requested mode>: the apply fails before any write to Cloudflare
  local n rc=0
  n=$(ncalls)
  apply_mode "$1" || rc=$?
  [[ $rc != 0 && -z $(writes_since "$n") ]]
}
txt_kept() { # the TXT record is still in the state with the production value
  local out
  out=$("$tofu_bin" -chdir="$ab" state show -no-color 'module.dns.cloudflare_dns_record.record["landing-verify"]' 2>/dev/null) || return 1
  grep -Fq "$verify_value" <<<"$out"
}
fields() { grep -E "^($1)=" | cut -d= -f2- | tr '\n' ' '; } # <key|key…>: values of those KEY=value lines
with_env() { # KEY=value… -- command…: runs the command with those variables exported, in a subshell
  (
    while [[ $1 != -- ]]; do
      export "${1?}"
      shift
    done
    shift
    "$@"
  )
}
fails() { ! "$@"; }
cf_zone_ssl() { # <mode>: sets the zone SSL mode directly on the mock (the zone as it is today)
  curl -sS -o /dev/null -X PATCH -H 'Authorization: Bearer dry-run' -H 'Content-Type: application/json' \
    -d "{\"value\": \"$1\"}" "$CLOUDFLARE_API_URL/zones/$TF_VAR_cloudflare_zone_id/settings/ssl"
}
seed_apex_with_prod() { # silent baseline setup for B2..B5 (pages applied with production TXT record)
  abt init -input=false -lockfile=readonly || { cat "$work/tofu.log" >&2; return 1; }
  write_prod_state
  apply_mode pages || { cat "$work/tofu.log" >&2; return 1; }
}

if [[ $dry_run_group == B1a ]]; then
check "apex-bridge: tofu init" abt init -input=false -lockfile=readonly

# Today's state, as the former site root left it: apex proxied to Pages, SSL strict, no TXT.
n=$(ncalls)
check "seed: former site state applied" abt apply -auto-approve -var apex_mode=pages \
  -target=cloudflare_pages_domain.landing -target='module.dns.cloudflare_dns_record.record["landing-route"]' \
  -target='module.dns.cloudflare_dns_record.record["landing-www"]' -target=module.edge
check "seed: zone SSL strict, as today" cf_zone_ssl strict
check "seed: apex proxied to $pages_target" test "$(writes_since "$n" | grep -c "CNAME $pages_target true")" = 1

# Production without state: only pages; no TXT record; railway refused before any write.
pos_out=$(position)
check "no prod state: apex-position -> production absent, not read" \
  test "$(sed -n 's/^production=//p' <<<"$pos_out")/$(sed -n 's/^production_state=//p' <<<"$pos_out")" = "absent/"
check "no prod state: pull request plan (keep) = 0 add, 1 change (SSL), 0 destroy" test "$(plan_counts keep)" = "0 1 0"
check "no prod state: plan guard accepts the first pages apply" guard_accepts pages
check "no prod state: railway refused, no write to Cloudflare" refused_no_write railway
check "no prod state: message 'apply production first' displayed" grep -q 'needs the web_domain output of infra/envs/prod' "$work/tofu.log"
n=$(ncalls)
check "no prod state: first pages apply" apply_mode pages
check "no prod state: only the zone SSL mode set to full" test "$(writes_since "$n")" = "PATCH settings/ssl - - - full"
check "no prod state: no drift" no_drift pages
check "guard: refuses a real plan that renames www and changes the redirect" \
  with_env TF_VAR_apex_domain=other.dryrun.test -- guard_refuses_plan pages
fi

# B1b starts from the former Pages state without production state, then exercises the complete
# production publish, cutover, rollback and invalid-mode path.
if [[ $dry_run_group == B1b ]]; then
  abt init -input=false -lockfile=readonly >/dev/null 2>&1 || {
    ko "apex-bridge: silent pages precondition init failed"
  }
  abt apply -auto-approve -var apex_mode=pages >/dev/null 2>&1 || {
    ko "apex-bridge: silent pages precondition apply failed"
  }
# Production applied: pages publishes the TXT record, then cutover and rollback move the apex only.
write_prod_state
check "apex-position: production state found and valid" test "$(pos_line production)" = ok
check "prod state: pages plan = 1 add (TXT), 0 change, 0 destroy" test "$(plan_counts pages)" = "1 0 0"
check "prod state: plan guard accepts the pages apply" guard_accepts pages
n=$(ncalls)
check "prod state: pages apply" apply_mode pages
check "prod state: only the TXT _railway-verify written, unproxied" \
  test "$(writes_since "$n")" = "POST dns_records TXT $verify_value false -" -a \
  "$(since "$n" | jq -s '[.[] | select(.method == "POST" and .body.name == "_railway-verify.dryrun.test")] | length')" = 1
check "prod state: no drift after pages" no_drift pages
check "cutover plan (railway) = 0 add, 1 change, 0 destroy" test "$(plan_counts railway)" = "0 1 0"
check "cutover: plan guard accepts" guard_accepts railway
n=$(ncalls)
check "cutover: apply railway" apply_mode railway
check "cutover: only the apex record written, proxied to $railway_target" only_apex_written "$n" "$railway_target"
check "cutover: no drift" no_drift railway
check "after cutover: apex-position records railway" test "$(pos_line apex_mode)" = railway
check "after cutover: keep resolves to railway (pull request plan: no change)" no_drift keep
check "after cutover: keep -> TF_VAR_apex_mode=railway" test "$(REQUESTED_APEX_MODE=keep position --export | head -n1)" = "export TF_VAR_apex_mode=railway"
check "rollback plan (pages) = 0 add, 1 change, 0 destroy" test "$(plan_counts pages)" = "0 1 0"
check "rollback: plan guard accepts" guard_accepts pages
n=$(ncalls)
check "rollback: apply pages" apply_mode pages
check "rollback: only the apex record written, proxied to $pages_target" only_apex_written "$n" "$pages_target"
check "rollback: no drift, TXT kept" no_drift pages
check "after rollback: keep resolves to pages" test "$(REQUESTED_APEX_MODE=keep position --export | head -n1)" = "export TF_VAR_apex_mode=pages"
for bad in vercel Railway; do
  n=$(ncalls)
  rc=0
  abt apply -auto-approve -var "apex_mode=$bad" || rc=$?
  check "apex_mode='$bad' refused by OpenTofu (rc=$rc), no write to Cloudflare" test "$rc" != 0 -a -z "$(writes_since "$n")"
  check "REQUESTED_APEX_MODE='$bad' refused by apex-position.sh" fails with_env REQUESTED_APEX_MODE="$bad" -- position --export
done
check "message 'apex_mode must be pages or railway' displayed" grep -q 'apex_mode must be pages or railway' "$work/tofu.log"
fi

# The way back never depends on production (from railway each time): production unreadable,
# without its output, for another domain, or without a target. pages still moves the apex back and
# keeps the TXT record as last applied; railway is refused before any write.
ab_cases=()
case $dry_run_group in
  B2) ab_cases=(corrupted no-output) ;;
  B3) ab_cases=(other-domain empty-target) ;;
  B4) ab_cases=(newer-tofu) ;;
esac
if ((${#ab_cases[@]})); then
seed_apex_with_prod
for case in "${ab_cases[@]}"; do
  write_prod_state
  apply_mode railway >/dev/null 2>&1 || {
    ko "prod $case: baseline railway setup failed"
    continue
  }
  case $case in
    corrupted) echo '{"version": 4, "lineage": "dry-run-prod", ' >"$prod_state"; want=unreadable ;;
    no-output) write_prod_state none; want=no-output ;;
    other-domain) write_prod_state "$(web_domain_json "$railway_target" "$verify_value" other.test)"; want=invalid ;;
    empty-target) write_prod_state "$(web_domain_json '' "$verify_value")"; want=invalid ;;
    newer-tofu) write_prod_state; jq '.terraform_version = "99.0.0"' "$prod_state" >"$prod_state.new"; mv "$prod_state.new" "$prod_state"; want=ok ;;
  esac
  check "prod $case: apex-position -> production=$want" test "$(pos_line production)" = "$want"
  if [[ $want != ok ]]; then
    check "prod $case: railway refused, no write to Cloudflare" refused_no_write railway
  fi
  check "prod $case: pages plan = apex only (0 add, 1 change, 0 destroy)" test "$(plan_counts pages)" = "0 1 0"
  n=$(ncalls)
  check "prod $case: pages apply moves the apex back only" apply_mode pages
  check "prod $case: only the apex record written" only_apex_written "$n" "$pages_target"
  check "prod $case: TXT record kept with its value" txt_kept
  check "prod $case: no drift" no_drift pages
done
fi

if [[ $dry_run_group == B4 ]]; then
# Empty verification value from production: never an empty TXT record (kept as last applied here).
write_prod_state "$(web_domain_json "$railway_target" '')"
check "prod empty verification value: pages plan, no change" no_drift pages
cp "$ab/terraform.tfstate" "$work/ab-saved.tfstate"
abt state rm 'module.dns.cloudflare_dns_record.record["landing-verify"]'
check "prod empty verification value, no TXT yet: no TXT record planned" \
  test "$(plan_json pages | jq '[.resource_changes[] | select(.address | test("landing-verify"))] | length')" = 0
cp "$work/ab-saved.tfstate" "$ab/terraform.tfstate"
write_prod_state
check "prod restored: no drift" no_drift pages

# Plan guard: fails closed on unreadable documents, and on every change it does not recognise.
route='module.dns.cloudflare_dns_record.record["landing-route"]'
verify='module.dns.cloudflare_dns_record.record["landing-verify"]'
ssl='module.edge.cloudflare_zone_setting.this["ssl"]'
synthetic() { # <address> <actions JSON> [before JSON] [after JSON]: a one-change plan document
  jq -n --arg a "$1" --argjson act "$2" --argjson b "${3:-null}" --argjson af "${4:-null}" \
    '{format_version: "1.2", resource_changes: [{address: $a, mode: "managed", change: {actions: $act, before: $b, after: $af}}]}'
}
guard_on() { printf '%s' "$1" >"$work/guard-synthetic.json" && guard "$work/guard-synthetic.json"; } # <document>
refused_by_guard() { # <document>: refused with the guard's own exit code 1 (not a jq crash)
  local rc=0
  guard_on "$1" || rc=$?
  [[ $rc == 1 ]]
}
apex_before='{"name": "dryrun.test", "type": "CNAME", "content": "gitfacet-site.pages.dev", "proxied": true}'
apex_after() { jq -c ". + $1" <<<"$apex_before"; } # <changes JSON>
check "guard: accepts the apex moved in place" guard_on "$(synthetic "$route" '["update"]' "$apex_before" "$(apex_after '{"content": "web1234.up.railway.app"}')")"
txt_after='{"name": "_railway-verify.dryrun.test", "type": "TXT", "content": "railway-verify=abc"}'
txt_with() { jq -c ". + $1" <<<"$txt_after"; } # <changes JSON>
check "guard: accepts the TXT created" guard_on "$(synthetic "$verify" '["create"]' null "$txt_after")"
check "guard: accepts the TXT value updated" guard_on "$(synthetic "$verify" '["update"]' "$(txt_with '{"content": "old"}')" "$txt_after")"
check "guard: accepts SSL set to full" guard_on "$(synthetic "$ssl" '["update"]' '{"value": "strict"}' '{"value": "full"}')"
for doc in '' '{}' 'null' '{"format_version": "1.2", "resource_changes": null}' '{"resource_changes": []}' \
  '{"format_version": "1.2", "resource_changes": [], "errored": true}' \
  '{"format_version": "1.2", "resource_changes": [], "errored": "true"}'; do
  check "guard: refuses the document '${doc:-<empty>}'" refused_by_guard "$doc"
done
check "guard: refuses a replace of the apex record" refused_by_guard "$(synthetic "$route" '["delete", "create"]' "$apex_before" "$apex_before")"
check "guard: refuses a forget of the apex record" refused_by_guard "$(synthetic "$route" '["forget"]' "$apex_before" null)"
check "guard: refuses a create of the apex record" refused_by_guard "$(synthetic "$route" '["create"]' null "$apex_before")"
check "guard: refuses an apex update that renames it" refused_by_guard "$(synthetic "$route" '["update"]' "$apex_before" "$(apex_after '{"name": "x.dryrun.test"}')")"
check "guard: refuses an apex update to type A" refused_by_guard "$(synthetic "$route" '["update"]' "$apex_before" "$(apex_after '{"type": "A"}')")"
check "guard: refuses an apex update to DNS only" refused_by_guard "$(synthetic "$route" '["update"]' "$apex_before" "$(apex_after '{"proxied": false}')")"
check "guard: refuses SSL set to off" refused_by_guard "$(synthetic "$ssl" '["update"]' '{"value": "full"}' '{"value": "off"}')"
check "guard: refuses an empty TXT value" refused_by_guard "$(synthetic "$verify" '["create"]' null "$(txt_with '{"content": ""}')")"
check "guard: refuses an apex update with an empty target" \
  refused_by_guard "$(synthetic "$route" '["update"]' "$apex_before" "$(apex_after '{"content": ""}')")"
check "guard: refuses a TXT record named as the apex" refused_by_guard "$(synthetic "$verify" '["create"]' null "$(txt_with '{"name": "dryrun.test"}')")"
check "guard: refuses a TXT update that renames it" \
  refused_by_guard "$(synthetic "$verify" '["update"]' "$txt_after" "$(txt_with '{"name": "_railway-verify.other.dryrun.test"}')")"
check "guard: refuses a TXT record of another type" refused_by_guard "$(synthetic "$verify" '["create"]' null "$(txt_with '{"type": "CNAME"}')")"
check "guard: refuses a no-op import outside the allow-list" refused_by_guard "$(jq -n \
  '{format_version: "1.2", resource_changes: [{address: "module.dns.cloudflare_dns_record.record[\"landing-www\"]", mode: "managed",
    change: {actions: ["no-op"], importing: {id: "0123"}, before: {}, after: {}}}]}')"
refused_because() { # <reason> <document>: refused with exit code 1, stating that reason
  local rc=0
  printf '%s' "$2" >"$work/guard-synthetic.json"
  bash "$root/infra/scripts/apex-plan-guard.sh" "$work/guard-synthetic.json" 2>"$work/guard-reason.log" >/dev/null || rc=$?
  cat "$work/guard-reason.log" >>"$work/tofu.log"
  [[ $rc == 1 ]] && grep -Fq "$1" "$work/guard-reason.log"
}
check "guard: an entry without change object -> refused, says so" \
  refused_because 'refused (no change object)' '{"format_version": "1.2", "resource_changes": [{"address": "x"}]}'
check "guard: actions given as text -> refused, says so" refused_because 'refused (actions is not a list of names)' \
  '{"format_version": "1.2", "resource_changes": [{"address": "x", "change": {"actions": "update"}}]}'
check "guard: empty actions -> refused, says so" refused_because 'refused (actions is not a list of names)' \
  '{"format_version": "1.2", "resource_changes": [{"address": "x", "change": {"actions": []}}]}'
check "guard: entries that are not objects -> refused, says so" refused_because 'refused (not a resource change object)' \
  '{"format_version": "1.2", "resource_changes": ["x", 3, null]}'
check "guard: refuses a delete of the TXT record" refused_by_guard "$(synthetic "$verify" '["delete"]' '{"type": "TXT", "content": "x"}' null)"
check "guard: refuses an update of www" refused_by_guard "$(synthetic 'module.dns.cloudflare_dns_record.record["landing-www"]' '["update"]' '{}' '{}')"
check "guard: refuses a change to the redirect ruleset" refused_by_guard "$(synthetic 'module.edge.cloudflare_ruleset.www_redirect' '["update"]' '{}' '{}')"

# apex-position.sh on states that do not exist: nothing (local backend) or the empty document the
# pg backend prints (stub tofu below, real Postgres further down).
check "apex-position: no states -> pages, production absent" test "$(
  APEX_STATE_JSON=$(local_src "$work/none.tfstate") PROD_STATE_JSON=$(local_src "$work/none.tfstate") \
    TOFU=$tofu_bin bash "$root/infra/scripts/apex-position.sh" 2>/dev/null | tr '\n' ' ')" = \
  "apex_mode=pages effective_apex_mode=pages production=absent railway_target= verification_name= verification_value= production_state= kept_verification= "
stubs=$work/stubs
mkdir -p "$stubs"
cat >"$stubs/tofu-empty-state" <<'STUB'
#!/usr/bin/env bash
# init succeeds; state pull prints what the pg backend prints for a state that does not exist.
[[ " $* " == *" state pull "* || " $* " == *" pull "* ]] &&
  printf '%s\n' '{"version":4,"terraform_version":"1.13.11","serial":0,"lineage":"","outputs":{},"resources":[],"check_results":null}'
exit 0
STUB
chmod +x "$stubs/tofu-empty-state"
check "apex-position: empty pg document for both states -> pages, production absent, not read" test "$(
  TOFU=$stubs/tofu-empty-state bash "$root/infra/scripts/apex-position.sh" 2>/dev/null | fields 'apex_mode|production|production_state')" = "pages absent  "
check "apex-position --export on empty pg documents: production unset" \
  test "$(TOFU=$stubs/tofu-empty-state bash "$root/infra/scripts/apex-position.sh" --export 2>/dev/null | tr '\n' ' ')" = \
  "export TF_VAR_apex_mode=pages unset TF_VAR_production_state unset TF_VAR_kept_verification "

# verify-production-web.sh and the go / no-go probe run against stub curl and dig.
cat >"$stubs/curl" <<'STUB'
#!/usr/bin/env bash
# Through the Railway edge (--connect-to): STUB_ROOT / STUB_HEALTH / STUB_SIGNIN, STUB_HEALTH_BODY,
# extra headers STUB_EXTRA. Public name: STUB_PUBLIC_CODE, STUB_PUBLIC_HEALTH_BODY.
hdr='' out='' fmt='' edge=0 url=''
while (($#)); do
  case $1 in
    -D) hdr=$2; shift ;;
    -o) out=$2; shift ;;
    -w) fmt=$2; shift ;;
    --max-time) shift ;;
    --connect-to) edge=1; shift ;;
    -*) ;;
    *) url=$1 ;;
  esac
  shift
done
path=/${url#https://*/}
[[ $url == https://*/* ]] || path=/
if ((edge)); then
  case $path in
    /api/health) code=${STUB_HEALTH:-200} body=${STUB_HEALTH_BODY-'{"ok":true}'} ;;
    /sign-in) code=${STUB_SIGNIN:-200} body='<html>sign in</html>' ;;
    *) code=${STUB_ROOT:-200} body='<html></html>' ;;
  esac
  extra=${STUB_EXTRA:-}
else
  code=${STUB_PUBLIC_CODE:-200} extra=''
  if [[ $path == /api/health ]]; then body=${STUB_PUBLIC_HEALTH_BODY-'{"ok":true}'}; else body='<html></html>'; fi
fi
headers=$(printf 'HTTP/2 %s\r\n%b\r\n' "$code" "$extra")
if [[ $hdr == - ]]; then printf '%s\n' "$headers"; elif [[ -n $hdr ]]; then printf '%s\n' "$headers" >"$hdr"; fi
if [[ -n $out ]]; then printf '%s' "$body" >"$out"; fi
if [[ -n $fmt ]]; then printf '%s' "$code"; fi
STUB
cat >"$stubs/dig" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "${STUB_TXT:-}"
STUB
chmod +x "$stubs/curl" "$stubs/dig"
probe() { PATH=$stubs:$PATH bash "$root/infra/scripts/apex-cutover-probe.sh" dryrun.test "$railway_target" _railway-verify "$verify_value" >>"$work/tofu.log" 2>&1; }
fallback='x-railway-fallback: true'
check "probe: go (TXT, /api/health 200 {\"ok\":true}, /sign-in 200)" with_env STUB_TXT="\"$verify_value\"" -- probe
check "probe: no go on today's answer (404, x-railway-fallback)" \
  fails with_env STUB_TXT="$verify_value" STUB_ROOT=404 STUB_HEALTH=404 STUB_SIGNIN=404 STUB_EXTRA="$fallback" -- probe
check "probe: no go on a 5xx" fails with_env STUB_TXT="$verify_value" STUB_ROOT=502 -- probe
check "probe: no go without the TXT record" fails with_env STUB_TXT= -- probe
check "probe: no go when /api/health is 200 but not the web app's body" \
  fails with_env STUB_TXT="$verify_value" STUB_HEALTH_BODY='<html>static</html>' -- probe
vpw() { # verify-production-web.sh with stubs; summary in $work/summary.md, output in $work/vpw.log
  : >"$work/summary.md"
  PATH=$stubs:$PATH GITHUB_STEP_SUMMARY=$work/summary.md WEB_DOMAIN=dryrun.test RAILWAY_TARGET=$railway_target \
    VERIFICATION_NAME=_railway-verify VERIFICATION_VALUE=$verify_value \
    bash "$root/infra/scripts/verify-production-web.sh" >"$work/vpw.log" 2>&1
}
check "verify-production, railway: health {\"ok\":true} and /sign-in 200 pass" with_env APEX_MODE=railway -- vpw
check "verify-production, railway: public 404 fails" fails with_env APEX_MODE=railway STUB_PUBLIC_CODE=404 -- vpw
check "verify-production, railway: a static site answering 200 everywhere fails" \
  fails with_env APEX_MODE=railway STUB_PUBLIC_HEALTH_BODY='<html>static</html>' -- vpw
check "verify-production, pages: public 404 and edge fallback do not fail" \
  with_env APEX_MODE=pages STUB_PUBLIC_CODE=404 STUB_ROOT=404 STUB_HEALTH=404 STUB_SIGNIN=404 STUB_EXTRA="$fallback" -- vpw
check "verify-production, pages: summary says the public front is not cut over" grep -q 'public front not cut over yet' "$work/summary.md"
check "verify-production, position unknown: a broken public front only warns" with_env APEX_MODE= STUB_PUBLIC_CODE=404 -- vpw
check "verify-production, position unknown: the warning is written" grep -q '::warning::apex position unknown' "$work/vpw.log"
check "verify-production, position unknown: a healthy public front passes" with_env APEX_MODE= -- vpw
fi

if [[ $dry_run_group == B5 ]]; then
seed_apex_with_prod
# The real pg backend (Docker): a state that does not exist prints an empty document, which must
# read as "no production"; an existing production state is read by apex-position.sh and by
# terraform_remote_state in a real apex-bridge plan; a state without outputs is "no-output".
if [[ ${DRY_RUN_SKIP_DOCKER:-0} == 1 ]] || ! docker info >/dev/null 2>&1; then
  if [[ ${DRY_RUN_REQUIRE_DOCKER:-0} == 1 ]]; then
    ko "apex-position on the pg backend: Docker is required but unavailable"
  else
    echo "SKIP   apex-position on the pg backend: Docker not available"
  fi
else
  pg_name=gf-dry-run-apex-$$
  docker run -d --name "$pg_name" -e POSTGRES_PASSWORD=dryrun -e POSTGRES_DB=tfstate -p 127.0.0.1::5432 \
    "${PG_IMAGE:-postgres:17-alpine@sha256:cc4e2396139bef278ab10859a6c70354cdf388d845381a01ca0aadce12f104c0}" >/dev/null
  pg_port=''
  for _ in $(seq 1 10); do
    candidate=$(docker port "$pg_name" 5432/tcp 2>/dev/null | head -n1 | sed 's/.*://')
    if [[ $candidate =~ ^[0-9]+$ ]]; then pg_port=$candidate; break; fi
    sleep 0.5
  done
  if [[ -z $pg_port ]]; then
    ko "pg: Docker published port unavailable"
    docker rm -f "$pg_name" >/dev/null 2>&1 || true
    pg_name=''
  else
   for _ in $(seq 1 90); do
    docker exec "$pg_name" psql -h 127.0.0.1 -U postgres -d tfstate -c 'SELECT 1' >/dev/null 2>&1 && break
    [[ $(docker inspect -f '{{.State.Running}}' "$pg_name" 2>/dev/null || echo false) == true ]] || break
    sleep 1
  done
  pg_conn="postgres://postgres:dryrun@127.0.0.1:$pg_port/tfstate?sslmode=disable"
  pg_src() { printf '{"backend": "pg", "config": {"conn_str": "%s", "schema_name": "%s"}}' "$pg_conn" "$1"; }
  pg_position() { # <apex schema> <prod schema> [--export]
    APEX_STATE_JSON=$(pg_src "$1") PROD_STATE_JSON=$(pg_src "$2") TOFU=$tofu_bin \
      bash "$root/infra/scripts/apex-position.sh" "${@:3}" 2>>"$work/tofu.log"
  }
  pg_push() { # <schema> <state file>: writes a state into the pg backend
    local d=$work/pg-push-$1
    mkdir -p "$d"
    printf 'terraform {\n  backend "pg" {}\n}\n' >"$d/backend.tf"
    "$tofu_bin" -chdir="$d" init -input=false -no-color -backend-config="conn_str=$pg_conn" \
      -backend-config="schema_name=$1" >>"$work/tofu.log" 2>&1 &&
      "$tofu_bin" -chdir="$d" state push -force -no-color "$2" >>"$work/tofu.log" 2>&1
  }
  pg_raw_pull_is_empty_document() { # what made B1: the pg backend prints a document, not nothing
    local d=$work/pg-raw
    mkdir -p "$d"
    printf 'terraform {\n  backend "pg" {}\n}\n' >"$d/backend.tf"
    "$tofu_bin" -chdir="$d" init -input=false -no-color -backend-config="conn_str=$pg_conn" \
      -backend-config=schema_name=raw >>"$work/tofu.log" 2>&1 &&
      "$tofu_bin" -chdir="$d" state pull | jq -e '.lineage == "" and .version == 4' >/dev/null
  }
  check "pg: state pull of a missing state prints an empty document (lineage \"\")" pg_raw_pull_is_empty_document
  check "pg: no states -> pages, production absent, production_state empty" \
    test "$(pg_position site_none prod_none | fields 'apex_mode|production|production_state')" = "pages absent  "
  check "pg: a missing prod state is never handed to OpenTofu" \
    grep -qx 'unset TF_VAR_production_state' <(pg_position site_none prod_none --export)
  write_prod_state none
  check "pg: prod state pushed with no outputs" pg_push prod_empty "$prod_state"
  check "pg: prod state without outputs -> no-output, not read" test "$(pg_position site_none prod_empty | sed -n 's/^production=//p')" = no-output
  write_prod_state
  check "pg: prod state pushed with web_domain" pg_push prod "$prod_state"
  check "pg: apex state pushed" pg_push site "$ab/terraform.tfstate"
  check "pg: valid prod state -> production ok" test "$(pg_position site prod | sed -n 's/^production=//p')" = ok
  pg_plan() { # the real apex-bridge plan, production read by terraform_remote_state on the pg backend
    local exports
    exports=$(REQUESTED_APEX_MODE=$1 pg_position site prod --export) && eval "$exports" && abt plan -detailed-exitcode
  }
  check "pg: real plan reads production through the pg backend (pages: no change)" pg_plan pages
  pg_plan_changes() { local rc=0; pg_plan "$1" || rc=$?; [[ $rc == 2 ]]; } # exit 2 = changes planned
  check "pg: real plan, railway through the pg backend (the apex change is planned)" pg_plan_changes railway
  docker rm -f "$pg_name" >/dev/null 2>&1 || true
  pg_name=''
  fi
fi
fi
adopt pages || true
unset TF_VAR_cloudflare_api_url TF_VAR_cloudflare_api_token TF_VAR_cloudflare_account_id \
  TF_VAR_cloudflare_zone_id TF_VAR_zone TF_VAR_apex_domain TF_VAR_production_state TF_VAR_kept_verification \
  TF_VAR_apex_mode APEX_DOMAIN

fi

if [[ $dry_run_group == A3 ]]; then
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
# shellcheck disable=SC2016 # literal workflow shell fragments are matched by grep
workflow_digest_invariants() {
  local f wf="$root/.github/workflows"
  for f in "$wf/cd-saas.yml" "$wf/stress.yml"; do
    ! grep -Fq "index .RepoDigests 0" "$f" || return 1
  done
  grep -Fq 'ghcr.io/$GATEWAY_REPO@sha256:' "$wf/cd-saas.yml" &&
    grep -Fq 'ghcr.io/$WEB_REPO@sha256:' "$wf/cd-saas.yml" &&
    grep -Fq 'ghcr.io/$GATEWAY_REPO@sha256:' "$wf/stress.yml"
}
check "workflow image digests: GHCR repository filtering is fail-closed" workflow_digest_invariants
# shellcheck disable=SC2016 # literal workflow expressions are matched by grep
iac_auth_cleanup_invariants() {
  local wf="$root/.github/workflows"
  local env
  for env in staging prod; do
    grep -Eq 'GOOGLE_CLIENT_ID[[:space:]]*= var\.google_client_id' "$root/infra/envs/$env/main.tf" &&
      grep -Eq 'GOOGLE_CLIENT_SECRET[[:space:]]*= var\.google_client_secret' "$root/infra/envs/$env/main.tf" &&
      grep -Eq 'GITHUB_OAUTH_CLIENT_ID[[:space:]]*= var\.github_oauth_client_id' "$root/infra/envs/$env/main.tf" &&
      grep -Eq 'GITHUB_OAUTH_CLIENT_SECRET[[:space:]]*= var\.github_oauth_client_secret' "$root/infra/envs/$env/main.tf" || return 1
  done
  [[ $(grep -Fc 'GOOGLE_CLIENT_SECRET: ${{ secrets.GOOGLE_CLIENT_SECRET }}' "$wf/cd-saas.yml") == 4 ]] &&
    [[ $(grep -Fc 'GITHUB_OAUTH_CLIENT_SECRET: ${{ secrets.GH_OAUTH_CLIENT_SECRET }}' "$wf/cd-saas.yml") == 4 ]] &&
    grep -Fq 'GOOGLE_CLIENT_ID: ${{ vars.GOOGLE_CLIENT_ID }}' "$wf/infra-ci.yml" &&
    grep -Fq 'GITHUB_OAUTH_CLIENT_ID: ${{ vars.GH_OAUTH_CLIENT_ID }}' "$wf/infra-ci.yml" &&
    grep -Fq 'GITHUB_OAUTH_CLIENT_SECRET: ${{ secrets.GH_OAUTH_CLIENT_SECRET }}' "$wf/infra-ci.yml" &&
    grep -Fq 'if [[ -n "${TF_VAR_otel_exporter_otlp_endpoint:-}" && -z "${TF_VAR_otel_exporter_otlp_headers:-}" ]]' "$wf/infra-ci.yml" &&
    grep -Fq 'export TF_VAR_otel_exporter_otlp_headers=plan' "$wf/infra-ci.yml" &&
    grep -Fq 'from = module.dns.restapi_object.record' "$root/infra/envs/staging/main.tf" &&
    grep -Fq 'from = module.dns.restapi_object.record' "$root/infra/envs/prod/main.tf"
}
check "staging/prod and workflows: Google client wired, legacy identity configuration gone" iac_auth_cleanup_invariants
# ---------------------------------------------------------------- 8. roots and unified Railway web contract
echo "== 8. OpenTofu root validity and unified Railway web contract"
validate_root() {
  local r=$1 data
  data=$work/tfdata-$(basename "$r")
  TF_DATA_DIR=$data "$tofu_bin" -chdir="$root/$r" init -backend=false -input=false -lockfile=readonly -no-color >>"$work/tofu.log" 2>&1 &&
    TF_DATA_DIR=$data "$tofu_bin" -chdir="$root/$r" validate -no-color >>"$work/tofu.log" 2>&1
}
for r in infra/envs/oss-demo infra/envs/apex-bridge infra/envs/staging infra/envs/prod infra/envs/stress \
  infra/tests/railway-fixture; do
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
# Production declares no apex record and no zone setting (envs/apex-bridge owns them) and exports
# the web custom domain values that envs/apex-bridge reads.
prod_domain_contract() {
  python3 - "$root/infra/envs/prod" "$root/infra/modules/railway/outputs.tf" <<'PY2'
import re, sys
d = sys.argv[1]
main, outputs = (open(f"{d}/{f}", encoding="utf-8").read() for f in ("main.tf", "outputs.tf"))
main = re.sub(r" +=", " =", main)  # tofu fmt aligns the equals signs
railway_outputs = open(sys.argv[2], encoding="utf-8").read()
needles = [
    # Railway gateway records plus the Resend sending-domain records (resend._domainkey, then send
    # and rsend in a second dns instance applied after the first): none touches the apex, its
    # _railway-verify record or www.
    '{ for k, r in module.railway.dns_records : k => r if startswith(k, "gateway-") }',
    'module.resend.dns_records',
    'module "dns_resend"',
    'records = module.resend.return_path_records',
    'depends_on = [module.dns]',
    'APP_URL = "https://' + '$' + '{var.web_domain}"',
    'GITHUB_APP_SLUG = var.github_app.slug',
    'GITHUB_WEBHOOK_SECRET',
]
forbidden = ['module "edge"', 'cloudflare_zone_setting', '"web-www"', '"web-route"', '"web-verify"', 'canonical_host']
ok = (all(n in main for n in needles) and not any(f in main for f in forbidden)
      and re.search(r'output "web_domain" \{.*?value\s*=\s*module\.railway\.web_domain', outputs, re.S)
      and all(k in railway_outputs for k in ('output "web_domain"', 'railway_custom_domain.web.dns_record_value',
                                             'railway_custom_domain.web.verification_record_value')))
sys.exit(0 if ok else 1)
PY2
}
check "prod: no apex record or zone setting, gateway records only, web_domain exported" prod_domain_contract
# modules/resend publishes what Resend shows for gitfacet.com (eu-west-1): DKIM TXT, a DMARC TXT, and CNAMEs
# send and rsend (no MX or TXT on send: a CNAME must be alone on its name). No provider needed.
resend_root=$work/resend-root
mkdir -p "$resend_root"
cat >"$resend_root/main.tf" <<EOF
module "resend" {
  source          = "$root/infra/modules/resend"
  domain          = "gitfacet.com"
  zone            = "gitfacet.com"
  dkim_public_key = "p=MIGfDRYRUN"
}
module "off" {
  source = "$root/infra/modules/resend"
  domain = "gitfacet.com"
  zone   = "gitfacet.com"
}
output "dkim" { value = module.resend.dns_records }
output "return_path" { value = module.resend.return_path_records }
output "off" { value = merge(module.off.dns_records, module.off.return_path_records) }
EOF
resend_records() {
  local data=$work/tfdata-resend out
  TF_DATA_DIR=$data "$tofu_bin" -chdir="$resend_root" init -backend=false -input=false -no-color >>"$work/tofu.log" 2>&1 &&
    TF_DATA_DIR=$data "$tofu_bin" -chdir="$resend_root" apply -auto-approve -input=false -no-color -state="$work/resend.tfstate" >>"$work/tofu.log" 2>&1 &&
    out=$(TF_DATA_DIR=$data "$tofu_bin" -chdir="$resend_root" output -json -state="$work/resend.tfstate") || return 1
  jq -e '
    (.dkim.value == {
      "resend-dkim": {name: "resend._domainkey", type: "TXT", data: "p=MIGfDRYRUN", priority: null},
      "resend-dmarc": {name: "_dmarc", type: "TXT", data: "v=DMARC1; p=none;", priority: null}}) and
    (.return_path.value == {
      "resend-send": {name: "send", type: "CNAME", data: "send.forge.rmta.net", priority: null},
      "resend-rsend": {name: "rsend", type: "CNAME", data: "rsend-euw1.forge.rmta.net", priority: null}}) and
    (.off.value == {})' <<<"$out" >/dev/null
}
check "modules/resend: DKIM and DMARC TXT, CNAMEs send and rsend (eu-west-1), nothing without a DKIM key" resend_records
resend_region_refused() {
  local data=$work/tfdata-resend
  printf 'module "us" {\n  source = "%s"\n  domain = "gitfacet.com"\n  zone   = "gitfacet.com"\n  region = "us-east-1"\n}\n' \
    "$root/infra/modules/resend" >"$resend_root/region.tf"
  TF_DATA_DIR=$data "$tofu_bin" -chdir="$resend_root" init -backend=false -input=false -no-color >>"$work/tofu.log" 2>&1 || return 1
  ! TF_DATA_DIR=$data "$tofu_bin" -chdir="$resend_root" validate -no-color >"$work/resend-region.out" 2>&1 &&
    grep -Fq 'region must be eu-west-1' "$work/resend-region.out"
}
check "modules/resend: region without a known rsend target refused" resend_region_refused
web_env_contracts() {
  python3 - "$root/infra/envs/staging/main.tf" "$root/infra/envs/prod/main.tf" "$root/infra/modules/railway/main.tf" <<'PY2'
import re, sys
staging, prod, railway = [open(p, encoding="utf-8").read() for p in sys.argv[1:]]
staging, prod = (re.sub(r" +=", " =", t) for t in (staging, prod))  # tofu fmt aligns the equals signs
web_needles = [
    'APP_URL = "https://' + '$' + '{var.web_domain}"',
    'GITHUB_APP_SLUG = var.github_app.slug',
    'GITHUB_WEBHOOK_SECRET',
]
module_needles = ['GITHUB_STATE_SECRET', 'healthcheck_path     = "/api/health"']
sys.exit(0 if all(all(n in t for n in web_needles) for t in (staging, prod)) and all(n in railway for n in module_needles) else 1)
PY2
}
check "staging and prod: APP_URL, GitHub slug/webhook secret, state secret, healthcheck" web_env_contracts
# Sign-in and the OIDC issuer are the web app of the same environment (Better Auth): the issuer and
# the token endpoint follow web_domain, and no legacy provider object or DNS record is declared any more. The
# gateway's /ready health check needs the issuer, so it is deployed after the web service.
auth_contract() {
  python3 - "$root/infra/envs/staging" "$root/infra/envs/prod" "$root/infra/modules/railway/main.tf" <<'PY2'
import re, sys
problems = []
web = 'https://' + '$' + '{var.web_domain}'
for d in sys.argv[1:3]:
    main, variables = (open(f"{d}/{f}", encoding="utf-8").read() for f in ("main.tf", "variables.tf"))
    main = re.sub(r" +=", " =", main)
    for needle in (f'oidc_issuer = "{web}/api/auth"', 'gfct_client_id = "gfct"', 'OIDC_ISSUER = local.oidc_issuer',
                   'OIDC_CLI_CLIENT_ID = local.gfct_client_id', f'GITFACET_TOKEN_ENDPOINT = "{web}/api/oauth/token"',
                   f'BETTER_AUTH_URL = "{web}"', 'BETTER_AUTH_SECRET = var.better_auth_secret',
                   'BETTER_AUTH_API_KEY = var.better_auth_api_key', 'SMTP_PASSWORD = var.resend_api_key'):
        if needle not in main:
            problems.append(f"{d}: missing {needle}")
    # Resend: one domain (gitfacet.com) whose DNS records only production publishes; staging
    # sends from it with its own key and a sender of its own.
    if d.endswith("/prod"):
        for needle in ('records = merge(', 'module.resend.dns_records', 'module.resend.return_path_records'):
            if needle not in main:
                problems.append(f"{d}: missing {needle}")
    else:
        if 'module.resend' in main or 'module "resend"' in main or 'resend_dkim_public_key' in variables:
            problems.append(f"{d}: staging must not publish Resend DNS records (envs/prod owns them)")
        if '"GitFacet Staging <no-reply@' + '$' + '{var.zone}>"' not in main:
            problems.append(f"{d}: staging sender must be GitFacet Staging <no-reply@<zone>>")
    if 'var.oidc_issuer' in main:
        problems.append(f"{d}: legacy issuer variable is back")
    for name in ("better_auth_secret", "better_auth_api_key", "google_client_secret", "resend_api_key"):
        block = re.search(r'variable "%s" \{.*?\n\}' % name, variables, re.S)
        if not block or not re.search(r"sensitive\s*=\s*true", block.group(0)):
            problems.append(f"{d}: variable {name} must be declared sensitive")
railway = open(sys.argv[3], encoding="utf-8").read()
gateway = railway[railway.index('resource "railway_service" "gateway"'):]
if not re.search(r"depends_on\s*=\s*\[railway_service\.web\]", gateway[:gateway.index("\n}\n")]):
    problems.append("modules/railway: the gateway must wait for the web service (its OIDC issuer)")
print("\n".join(problems), file=sys.stderr)
sys.exit(1 if problems else 0)
PY2
}
check "staging and prod: issuer and token endpoint on the web app, no legacy provider left, secrets sensitive, gateway after web" auth_contract
demo_better_auth_contract() {
    grep -Fq 'oidc_issuer    = "https://gitfacet.com/api/auth"' "$root/infra/envs/oss-demo/main.tf" &&
    ! grep -Fq 'var.oidc_issuer' "$root/infra/envs/oss-demo/main.tf" &&
    ! grep -Fq 'OIDC_MAX_LIFETIME_SECS' "$root/infra/envs/oss-demo/main.tf"
}
check "oss-demo: Better Auth issuer and no legacy provider" demo_better_auth_contract
# shellcheck disable=SC2016 # variables are evaluated inside the subshell
tofu_env_maps_auth_vars() {
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" BETTER_AUTH_SECRET=s1 BETTER_AUTH_API_KEY=k1 CLERK_SECRET_KEY=legacy \
    GOOGLE_CLIENT_ID=g1 GOOGLE_CLIENT_SECRET=gs1 GITHUB_OAUTH_CLIENT_ID=gh1 GITHUB_OAUTH_CLIENT_SECRET=ghs1 \
    RESEND_API_KEY=r1 RESEND_DKIM_PUBLIC_KEY=p=d1 RESEND_REGION=eu-west-1 bash -c '
    source "$1"
    [[ "$TF_VAR_better_auth_secret $TF_VAR_better_auth_api_key" == "s1 k1" ]] &&
      [[ "$TF_VAR_resend_api_key $TF_VAR_resend_dkim_public_key $TF_VAR_resend_region" == "r1 p=d1 eu-west-1" ]] &&
      [[ "$TF_VAR_google_client_id $TF_VAR_google_client_secret" == "g1 gs1" ]] &&
      [[ "$TF_VAR_github_oauth_client_id $TF_VAR_github_oauth_client_secret" == "gh1 ghs1" ]] &&
      [[ -z "${TF_VAR_clerk_secret_key:-}" && -z "${CLERK_API_KEY:-}" ]]
  ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh: maps Better Auth and Google values without legacy provider variables" tofu_env_maps_auth_vars
# The apex bridge keeps the addresses of the former site root (same state, in-place updates), takes
# the Railway target and verification value from the prod state only (no constant), defaults to
# pages, keeps SSL full in both positions, and never modifies or destroys the Pages project.
apex_bridge_contract() {
  python3 - "$root/infra/envs/apex-bridge" <<'PY2'
import re, sys
d = sys.argv[1]
backend, main, variables, outputs = (open(f"{d}/{f}", encoding="utf-8").read()
                                     for f in ("backend.tf", "main.tf", "variables.tf", "outputs.tf"))
def default(name):
    m = re.search(r'variable "%s" \{.*?default\s*=\s*("[^"]*"|true|false|null)' % name, variables, re.S)
    return m and m.group(1).strip('"')
everything = main + variables + outputs
ok = (
    'schema_name = "site"' in backend
    and all(k in main for k in ('landing-route = {', 'landing-verify = {', 'landing-www = {',
                                'resource "cloudflare_pages_project" "landing"',
                                'resource "cloudflare_pages_domain" "landing"', 'module "edge"',
                                'data "terraform_remote_state" "prod"',
                                'count   = var.production_state == null ? 0 : 1',
                                'data    = local.apex_target', 'settings       = { ssl = "full" }'))
    and main.count('prevent_destroy = true') == 2 and main.count('ignore_changes  = all') == 2
    and default("apex_mode") == "pages" and default("production_state") == "null"
    and default("kept_verification") == "null"
    and 'variable "railway_target"' not in variables and 'variable "railway_verification"' not in variables
    and not re.search(r'railway-verify=[0-9a-f]{8}|[a-z0-9]+\.up\.railway\.app', everything)
    and "apex_mode = railway needs the web_domain output of infra/envs/prod" in outputs
)
sys.exit(0 if ok else 1)
PY2
}
check "apex-bridge: site state addresses, pages by default, Railway values from prod only, SSL full" apex_bridge_contract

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
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" GH_APP_ID=id GH_APP_SLUG=slug \
    GH_APP_PRIVATE_KEY=key GH_APP_WEBHOOK_SECRET=hook GH_APP_CLIENT_ID=client \
    GH_APP_CLIENT_SECRET=secret bash -c '
      source "$1"
      jq -e ".id == \"id\" and .slug == \"slug\" and .webhook_secret == \"hook\"" <<<"$TF_VAR_github_app" >/dev/null
    ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh: GitHub App slug included in TF_VAR_github_app" tofu_env_maps_github_app
# shellcheck disable=SC2016 # variables are evaluated inside the child shell
tofu_env_maps_storage_vars() {
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" \
    GH_STORAGE_MODE=github GH_STORAGE_APP_ID=id GH_STORAGE_APP_PRIVATE_KEY=key GH_STORAGE_ORG=org \
    GH_STORAGE_INSTALLATION_ID=123 GH_STORAGE_POOL=pool GH_STORAGE_MUTATION_CONCURRENCY=2 \
    GH_STORAGE_MUTATION_MIN_INTERVAL_MS=50 GH_STORAGE_MAX_RETRIES=4 bash -c '
      source "$1"
      [[ "$TF_VAR_github_storage_mode" == github &&
         "$TF_VAR_github_storage_app_id" == id &&
         "$TF_VAR_github_storage_app_private_key" == key &&
         "$TF_VAR_github_storage_org" == org &&
         "$TF_VAR_github_storage_installation_id" == 123 &&
         "$TF_VAR_github_storage_pool" == pool &&
         "$TF_VAR_github_storage_mutation_concurrency" == 2 &&
         "$TF_VAR_github_storage_mutation_min_interval_ms" == 50 &&
         "$TF_VAR_github_storage_max_retries" == 4 ]]
    ' _ "$root/infra/scripts/tofu-env.sh"
}
check "tofu-env.sh: maps all nine GH_STORAGE_* values" tofu_env_maps_storage_vars
# shellcheck disable=SC2016 # read the exported variables in the isolated child
ci_env() {
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" "$@" bash -c '
    source "$1"
    jq -n "{app: (env.TF_VAR_github_ci_app | if . then fromjson else null end), audience: env.TF_VAR_github_ci_oidc_audience}"
  ' _ "$root/infra/scripts/tofu-env.sh"
}
ci_app_values=(GH_CI_APP_ID=123 GH_CI_APP_SLUG=ci GH_CI_APP_PRIVATE_KEY=key GH_CI_APP_CLIENT_ID=client GH_CI_APP_CLIENT_SECRET=secret)
ci_env_complete() {
  ci_env "${ci_app_values[@]}" GH_CI_OIDC_AUDIENCE=custom |
    jq -e '. == {app: {id:"123", slug:"ci", private_key:"key", client_id:"client", client_secret:"secret"}, audience:"custom"}' >/dev/null &&
    ci_env GITHUB_CI_MODE=github "${ci_app_values[@]/#GH_/GITHUB_}" |
    jq -e '.app.slug == "ci" and .audience == null' >/dev/null
}
check "tofu-env.sh: complete CI App and local GITHUB_CI_* fallback" ci_env_complete
ci_env_partial() {
  ci_env GH_CI_MODE=github GH_CI_APP_ID=canary-id GH_CI_APP_PRIVATE_KEY=canary-key GH_CI_OIDC_AUDIENCE=canary-aud \
    >"$work/ci-partial.json" 2>"$work/ci-partial.err" &&
    jq -e '.app == null and .audience == null' "$work/ci-partial.json" >/dev/null &&
    [[ $(wc -l <"$work/ci-partial.err") -eq 1 ]] &&
    grep -q 'GH_CI_APP_SLUG.*GH_CI_APP_CLIENT_ID.*GH_CI_APP_CLIENT_SECRET' "$work/ci-partial.err" &&
    ! grep -q 'canary' "$work/ci-partial.err"
}
check "tofu-env.sh: partial CI App warns once with missing names only and stays unset" ci_env_partial
ci_env_disabled() {
  ci_env GH_CI_MODE=disabled "${ci_app_values[@]}" GH_CI_OIDC_AUDIENCE=custom |
    jq -e '.app == null and .audience == null' >/dev/null
}
check "tofu-env.sh: disabled overrides complete CI App" ci_env_disabled
ci_env_invalid() {
  ! ci_env GH_CI_MODE=mock > /dev/null 2>"$work/ci-invalid.err" &&
    grep -q 'GH_CI_MODE.*github.*disabled' "$work/ci-invalid.err"
}
check "tofu-env.sh: invalid CI mode fails with allowed modes" ci_env_invalid
fly_env() {
  # shellcheck disable=SC2016 # read the exported variables in the isolated child
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" "$@" bash -c '
    source "$1"
    jq -cn "[env.TF_VAR_ci_job_oidc_private_key, env.TF_VAR_fly_api_token, env.TF_VAR_fly_ci_org, env.TF_VAR_fly_ci_runner_image, env.TF_VAR_fly_ci_region, env.TF_VAR_fly_ci_oidc_audience]"
  ' _ "$root/infra/scripts/tofu-env.sh"
}
fly_values=(FLY_API_TOKEN=canary-token FLY_CI_ORG=ci-org FLY_CI_RUNNER_IMAGE=ghcr.io/gitfacet/ci-runner:v2)
fly_env_modes() {
  local off='[null,null,null,null,null,null]' key_only='["canary-key",null,null,null,null,null]'
  [[ $(fly_env) == "$off" &&
     $(fly_env CI_JOB_OIDC_PRIVATE_KEY=canary-key) == "$key_only" &&
     $(fly_env FLY_CI_MODE=disabled CI_JOB_OIDC_PRIVATE_KEY=canary-key "${fly_values[@]}") == "$key_only" &&
     $(fly_env CI_JOB_OIDC_PRIVATE_KEY=canary-key FLY_CI_REGION=fra "${fly_values[@]}") == \
       '["canary-key","canary-token","ci-org","ghcr.io/gitfacet/ci-runner:v2","fra",""]' &&
     $(fly_env "${fly_values[@]}" 2>"$work/fly-partial.err") == "$off" ]] &&
    [[ $(cat "$work/fly-partial.err") == "Warning: managed CI disabled; missing CI_JOB_OIDC_PRIVATE_KEY" ]] &&
    ! fly_env FLY_CI_MODE=mock >/dev/null 2>&1
}
check "tofu-env.sh: managed CI needs its three settings and the job identity key" fly_env_modes
ci_workflow_env() {
  python3 - "$1" "$2" <<'PY2'
import json, subprocess, sys
try:
    import yaml
    wf = yaml.safe_load(open(sys.argv[1], encoding="utf-8"))
except ImportError:
    wf = json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", sys.argv[1]], text=True))
jobs = {name: job["env"] for name, job in wf["jobs"].items() if "GH_STORAGE_APP_ID" in job.get("env", {})}
if len(jobs) != int(sys.argv[2]):
    sys.exit("unexpected number of storage App jobs")
for job, env in jobs.items():
    for source, keys in (("secrets", ("APP_ID", "APP_PRIVATE_KEY", "APP_CLIENT_ID", "APP_CLIENT_SECRET")),
                         ("vars", ("APP_SLUG", "MODE", "OIDC_AUDIENCE"))):
        for key in keys:
            name = "GH_CI_" + key
            if env.get(name) != "${{ %s.%s }}" % (source, name):
                sys.exit(f"{job}: expected {source}.{name}")
    for source, names in (("secrets", ("CI_JOB_OIDC_PRIVATE_KEY", "FLY_API_TOKEN")),
                          ("vars", ("FLY_CI_MODE", "FLY_CI_ORG", "FLY_CI_RUNNER_IMAGE", "FLY_CI_REGION", "FLY_CI_OIDC_AUDIENCE"))):
        for name in names:
            if env.get(name) != "${{ %s.%s }}" % (source, name):
                sys.exit(f"{job}: expected {source}.{name}")
PY2
}
check "cd-saas.yml: each storage job passes all CI settings" ci_workflow_env "$wf/cd-saas.yml" 4
check "infra-ci.yml: each storage job passes all CI settings" ci_workflow_env "$wf/infra-ci.yml" 1
no_forbidden_github_secrets() {
  ! grep -Eq '(secrets|vars)\.(GITHUB_APP_|GITHUB_STORAGE_|GITHUB_CI_)|set_secret GITHUB_|set_variable GITHUB_|gh (secret|variable) set GITHUB_' \
    "$wf/infra-ci.yml" "$wf/cd-saas.yml" "$root/infra/github-app/create-app.sh" "$root/infra/github-app/create-storage-app.sh"
}
check "workflows and app helpers: no forbidden GITHUB_* secret or variable names" no_forbidden_github_secrets
# A fake `gh` comes first in PATH for every create-app.sh call: it answers success to everything
# and logs its arguments, so a regression can never write real GitHub secrets.
fake_bin=$work/fake-bin
mkdir -p "$fake_bin"
cat >"$fake_bin/gh" <<'FAKEGH'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${FAKE_GH_LOG:?}"
if [[ ${FAKE_GH_FAIL:-0} == 1 ]]; then echo "gh: fake API failure (HTTP 502)" >&2; exit 1; fi
if [[ ${FAKE_GH_FAIL_ORG:-0} == 1 && $1 == api && $2 == orgs/* && $2 != */installations ]]; then echo "gh: organization missing" >&2; exit 1; fi
if [[ $1 == api && -n ${FAKE_GH_JSON:-} ]]; then cat "$FAKE_GH_JSON"; exit 0; fi
if [[ $1 == variable && $2 == get && -n ${FAKE_GH_VARIABLE:-} ]]; then printf '%s\n' "$FAKE_GH_VARIABLE"; exit 0; fi
if [[ $1 == secret ]]; then cat >/dev/null; fi
exit 0
FAKEGH
chmod +x "$fake_bin/gh"
create_app() { # <args…>: create-app.sh with the fake gh and a throwaway state directory
  PATH="$fake_bin:$PATH" FAKE_GH_LOG=$work/fake-gh.log XDG_STATE_HOME=$work/xdg-state \
    bash "$root/infra/github-app/create-app.sh" "$@"
}
create_app_resume_guards() { # rejects an incomplete saved response before calling gh, and keeps it
  local f=$work/github-app-incomplete.json
  printf '{"id":1,"slug":"s","pem":"","webhook_secret":"w","client_id":"c","client_secret":"x"}\n' >"$f"
  : >"$work/fake-gh.log"
  ! create_app staging --from-file "$f" 2>/dev/null &&
    [[ -f $f && ! -s $work/fake-gh.log ]] &&
    ! create_app staging --dry-run --from-file "$f" 2>/dev/null &&
    create_app staging --dry-run | jq -e '.name == "GitFacet Staging"' >/dev/null
}
check "create-app.sh: --from-file validates the saved response; --dry-run unchanged" create_app_resume_guards
create_app_resume_writes() { # positive control: a complete saved response writes the six secrets
  local f=$work/github-app-complete.json
  printf '{"id":1,"slug":"s","pem":"p","webhook_secret":"w","client_id":"c","client_secret":"x"}\n' >"$f"
  : >"$work/fake-gh.log"
  create_app staging --from-file "$f" >/dev/null 2>&1 &&
    [[ $(grep -c '^secret set GH_APP_' "$work/fake-gh.log") == 6 && ! -e $f ]] &&
    ! grep -Fq 'variable set' "$work/fake-gh.log"
}
check "create-app.sh: a complete --from-file writes six secrets (fake gh), then deletes the file" create_app_resume_writes

ci_app_dry_run() {
  create_app "$1" --ci --dry-run | jq -e --arg name "$2" --arg url "$3" '
    .name == $name and .public == true and .url == $url and .request_oauth_on_install == true
    and .callback_urls == [$url + "/api/github/ci/callback"] and (has("setup_url") | not)
    and .redirect_url == "http://127.0.0.1:8765/created" and .hook_attributes.active == false
    and (.hook_attributes.url | startswith($url + "/")) and .default_events == []
    and .default_permissions == {administration:"write", actions:"write", contents:"write", secrets:"write",
      actions_variables:"write", workflows:"write", metadata:"read", members:"read"}' >/dev/null
}
check "create-app.sh --ci: public staging App" ci_app_dry_run staging "GitFacet CI Staging" https://staging.gitfacet.com
check "create-app.sh --ci: public production App" ci_app_dry_run production "GitFacet CI" https://gitfacet.com
ci_app_resume() {
  local f=$work/ci-app.json log=$work/fake-gh.log
  : >"$log"
  printf '%s\n' '{"id":1,"slug":"ci","pem":"key","client_id":"c"}' >"$f"
  ! create_app staging --ci --from-file "$f" 2>/dev/null && [[ -f $f && ! -s $log ]] || return 1
  printf '%s\n' '{"id":1,"slug":"ci","pem":"key","client_id":"c","client_secret":"s"}' >"$f"
  ! create_app staging --from-file "$f" 2>/dev/null && [[ -f $f && ! -s $log ]] || return 1
  create_app staging --ci --from-file "$f" >"$work/ci-app.out" &&
    [[ ! -e $f && $(grep -c '^secret set ' "$log") == 4 && $(grep -c '^variable set ' "$log") == 1 ]] &&
    grep -q '^secret set GH_CI_APP_ID --env staging ' "$log" &&
    grep -q '^secret set GH_CI_APP_PRIVATE_KEY --env staging ' "$log" &&
    grep -q '^secret set GH_CI_APP_CLIENT_ID --env staging ' "$log" &&
    grep -q '^secret set GH_CI_APP_CLIENT_SECRET --env staging ' "$log" &&
    grep -q '^variable set GH_CI_APP_SLUG --body ci --env staging ' "$log" &&
    grep -q 'cd-saas.*Workspace Settings' "$work/ci-app.out"
}
check "create-app.sh --ci: validate before gh, then write four secrets and slug without a webhook secret" ci_app_resume

storage_app() { # <args…>: storage helper with fake gh and throwaway state
  PATH="$fake_bin:$PATH" FAKE_GH_LOG=$work/fake-gh.log XDG_STATE_HOME=$work/xdg-storage \
    bash "$root/infra/github-app/create-storage-app.sh" "$@"
}
storage_app_dry_runs() {
  storage_app staging --dry-run | jq -e '.name == "gitfacet-storage-staging" and .url == "https://staging.gitfacet.com" and .redirect_url == "http://127.0.0.1:8765/created"' >/dev/null &&
    storage_app production --dry-run | jq -e '.name == "gitfacet-storage" and .url == "https://gitfacet.com"' >/dev/null &&
    storage_app staging --org storage-example --port 9876 --dry-run | jq -e '.name == "gitfacet-storage-staging" and .redirect_url == "http://127.0.0.1:9876/created"' >/dev/null
}
check "create-storage-app.sh: staging, production, --org and --port dry runs" storage_app_dry_runs
storage_app_incomplete() {
  local f=$work/storage-incomplete.json
  printf '{"id":1,"slug":"storage","pem":""}\n' >"$f"
  : >"$work/fake-gh.log"
  ! storage_app staging --from-file "$f" >/dev/null 2>&1 && [[ -f $f && ! -s $work/fake-gh.log ]]
}
check "create-storage-app.sh: incomplete --from-file rejected before gh" storage_app_incomplete
storage_app_complete() {
  local f=$work/storage-complete.json
  printf '{"id":123,"slug":"storage","pem":"storage-private-key"}\n' >"$f"
  : >"$work/fake-gh.log"
  storage_app staging --from-file "$f" >/dev/null 2>&1 &&
    [[ ! -e $f ]] &&
    [[ $(grep -c '^secret set GH_STORAGE_APP_' "$work/fake-gh.log") == 2 ]] &&
    grep -q '^variable set GH_STORAGE_APP_SLUG ' "$work/fake-gh.log"
}
check "create-storage-app.sh: complete --from-file writes two secrets and slug variable" storage_app_complete
storage_installations=$work/storage-installations.json
printf '%s\n' '{"installations":[{"id":77,"app_slug":"storage","permissions":{"administration":"write","contents":"write"}}]}' >"$storage_installations"
storage_app_sync() {
  : >"$work/fake-gh.log"
  PATH="$fake_bin:$PATH" FAKE_GH_LOG=$work/fake-gh.log FAKE_GH_JSON=$storage_installations \
    XDG_STATE_HOME=$work/xdg-storage bash "$root/infra/github-app/create-storage-app.sh" staging --org storage-example --sync-installation >/dev/null 2>&1 &&
    grep -q 'variable set GH_STORAGE_MODE --body github ' "$work/fake-gh.log" &&
    grep -q 'variable set GH_STORAGE_ORG --body storage-example ' "$work/fake-gh.log" &&
    grep -q 'variable set GH_STORAGE_INSTALLATION_ID --body 77 ' "$work/fake-gh.log"
}
check "create-storage-app.sh: --sync-installation writes mode, org and installation ID" storage_app_sync
storage_app_missing_org() {
  PATH="$fake_bin:$PATH" FAKE_GH_LOG=$work/fake-gh.log FAKE_GH_FAIL_ORG=1 \
    XDG_STATE_HOME=$work/xdg-storage bash "$root/infra/github-app/create-storage-app.sh" staging --org missing-org --sync-installation >/dev/null 2>"$work/storage-missing-org.err" && return 1
  grep -q 'https://github.com/organizations/plan' "$work/storage-missing-org.err"
}
check "create-storage-app.sh: missing organization fails with creation guidance" storage_app_missing_org
storage_app_missing_installation() {
  printf '%s\n' '{"installations":[]}' >"$work/storage-empty-installations.json"
  PATH="$fake_bin:$PATH" FAKE_GH_LOG=$work/fake-gh.log FAKE_GH_JSON=$work/storage-empty-installations.json \
    XDG_STATE_HOME=$work/xdg-storage bash "$root/infra/github-app/create-storage-app.sh" staging --org storage-example --app-slug storage --sync-installation >/dev/null 2>"$work/storage-missing-installation.err" && return 1
  grep -q 'not installed' "$work/storage-missing-installation.err"
}
check "create-storage-app.sh: missing installation fails clearly" storage_app_missing_installation
storage_app_ambiguous() {
  printf '%s\n' '{"installations":[{"id":1,"app_slug":"one","permissions":{"administration":"write","contents":"write"}},{"id":2,"app_slug":"two","permissions":{"administration":"write","contents":"write"}}]}' >"$work/storage-ambiguous-installations.json"
  PATH="$fake_bin:$PATH" FAKE_GH_LOG=$work/fake-gh.log FAKE_GH_JSON=$work/storage-ambiguous-installations.json \
    XDG_STATE_HOME=$work/xdg-storage env -u FAKE_GH_VARIABLE bash "$root/infra/github-app/create-storage-app.sh" staging --org storage-example --sync-installation >/dev/null 2>"$work/storage-ambiguous.err" && return 1
  grep -q 'Available app slugs: one, two' "$work/storage-ambiguous.err" && grep -q -- '--app-slug' "$work/storage-ambiguous.err"
}
check "create-storage-app.sh: ambiguous installations fail with available slugs" storage_app_ambiguous

# Production only ships the current head of main (assert-main-head.sh, fake gh answering
# the compare API with a fixture). Any commit ahead of the requested SHA is refused, including
# an automated-looking commit.
sha_a=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
compare_fixture() { # <status> <commit spec…>: spec = bot:file[,file…] or human:file[,file…]
  local status=$1 commits='[]' files='[]' spec kind f n=0 ahead=0 behind=0
  shift
  for spec in "$@"; do
    kind=${spec%%:*} n=$((n + 1))
    case $kind in
      bot) commits=$(jq -c --arg s "$(printf 'c%039d' "$n")" '. + [{sha: $s, author: {login: "github-actions[bot]"},
        commit: {author: {name: "github-actions[bot]"}, message: "chore(ci): automated update"}, parents: [{sha: "p"}]}]' <<<"$commits") ;;
      human) commits=$(jq -c --arg s "$(printf 'c%039d' "$n")" '. + [{sha: $s, author: {login: "someone"},
        commit: {author: {name: "Someone"}, message: "feat: change"}, parents: [{sha: "p"}]}]' <<<"$commits") ;;
    esac
    for f in ${spec#*:}; do files=$(jq -c --arg f "$f" '. + [{filename: $f, status: "modified"}]' <<<"$files"); done
  done
  case $status in ahead) ahead=$n ;; behind) behind=2 ;; diverged) ahead=$n behind=1 ;; esac
  jq -n --arg st "$status" --argjson a "$ahead" --argjson b "$behind" --argjson c "$commits" --argjson f "$files" \
    '{status: $st, ahead_by: $a, behind_by: $b, total_commits: $a, commits: $c, files: $f}' >"$work/compare.json"
}
head_check() { # [fail]: exit code of assert-main-head.sh against $work/compare.json; stderr in $work/head.err
  local rc=0 fail=0
  [[ ${1:-} == fail ]] && fail=1
  PATH="$fake_bin:$PATH" FAKE_GH_LOG=$work/fake-gh.log FAKE_GH_FAIL=$fail FAKE_GH_JSON=$work/compare.json \
    GITHUB_REPOSITORY=o/r bash "$root/infra/scripts/assert-main-head.sh" "$sha_a" >/dev/null 2>"$work/head.err" || rc=$?
  echo "$rc"
}
compare_fixture identical
check "assert-main-head.sh: commit equal to the head of main accepted" test "$(head_check)" = 0
compare_fixture ahead "bot:server/src/main.rs"
check "assert-main-head.sh: bot-looking main-ahead commit refused" test "$(head_check)" = 1
compare_fixture ahead "human:web/app.ts"
check "assert-main-head.sh: human main-ahead commit refused" test "$(head_check)" = 1
compare_fixture behind
check "assert-main-head.sh: main behind the commit refused" test "$(head_check)" = 1
compare_fixture diverged
check "assert-main-head.sh: main diverged from the commit refused" test "$(head_check)" = 1
printf '<html>' >"$work/compare.json"
check "assert-main-head.sh: malformed answer refused" test "$(head_check)" = 1
head_api_error_visible() { [[ $(head_check fail) == 1 ]] && grep -Fq 'fake API failure (HTTP 502)' "$work/head.err"; }
check "assert-main-head.sh: API error refused, gh's error message kept" head_api_error_visible
# Production only promotes the images staging runs (assert-staging-runs.sh, fake tofu answering
# the staging output deployed_images).
cat >"$fake_bin/tofu" <<'FAKETOFU'
#!/usr/bin/env bash
if [[ ${FAKE_TOFU_FAIL:-0} == 1 ]]; then echo "Error: fake state backend unreachable" >&2; exit 1; fi
[[ $* == *"output -json deployed_images"* ]] || { echo "fake tofu: unexpected call: $*" >&2; exit 1; }
cat "${FAKE_TOFU_IMAGES:?}"
FAKETOFU
chmod +x "$fake_bin/tofu"
img_gw_new=ghcr.io/gitfacet/gitfacet-gateway-saas@sha256:$(printf '1%.0s' {1..64})
img_gw_old=ghcr.io/gitfacet/gitfacet-gateway-saas@sha256:$(printf '2%.0s' {1..64})
img_web_new=ghcr.io/gitfacet/gitfacet-web@sha256:$(printf '3%.0s' {1..64})
img_web_old=ghcr.io/gitfacet/gitfacet-web@sha256:$(printf '4%.0s' {1..64})
staging_check() { # <staging state answer (JSON) or "fail">: exit code of assert-staging-runs.sh for the new images
  local rc=0 fail=0
  if [[ $1 == fail ]]; then fail=1; else printf '%s' "$1" >"$work/staging-images.json"; fi
  TOFU=$fake_bin/tofu FAKE_TOFU_FAIL=$fail FAKE_TOFU_IMAGES=$work/staging-images.json \
    bash "$root/infra/scripts/assert-staging-runs.sh" "$img_gw_new" "$img_web_new" >/dev/null 2>"$work/staging.err" || rc=$?
  echo "$rc"
}
check "assert-staging-runs.sh: staging runs the images this run deployed (normal case) accepted" \
  test "$(staging_check "{\"gateway\":\"$img_gw_new\",\"web\":\"$img_web_new\"}")" = 0
check "assert-staging-runs.sh: after rollback-staging (previous images restored) refused" \
  test "$(staging_check "{\"gateway\":\"$img_gw_old\",\"web\":\"$img_web_old\"}")" = 1
check "assert-staging-runs.sh: only the gateway rolled back refused" \
  test "$(staging_check "{\"gateway\":\"$img_gw_old\",\"web\":\"$img_web_new\"}")" = 1
check "assert-staging-runs.sh: only the web app rolled back refused" \
  test "$(staging_check "{\"gateway\":\"$img_gw_new\",\"web\":\"$img_web_old\"}")" = 1
check "assert-staging-runs.sh: no images recorded in staging refused" test "$(staging_check '{}')" = 1
check "assert-staging-runs.sh: malformed state answer refused" test "$(staging_check '<html>')" = 1
staging_error_visible() { [[ $(staging_check fail) == 1 ]] && grep -Fq 'fake state backend unreachable' "$work/staging.err"; }
check "assert-staging-runs.sh: unreadable staging state refused, tofu's error kept" staging_error_visible
check "assert-staging-runs.sh: empty image argument refused" \
  test "$(bash "$root/infra/scripts/assert-staging-runs.sh" "" "$img_web_new" >/dev/null 2>&1; echo $?)" = 64
# Sign-in settings of staging and production (assert-auth-config.sh). Fake values only.
auth_secret=0123456789abcdef0123456789abcdef
auth_cfg() { # <env> [VAR=value…]: exit code of assert-auth-config.sh; its output in $work/auth.out
  local env_name=$1 rc=0
  shift
  env -i PATH="$PATH" "$@" bash "$root/infra/scripts/assert-auth-config.sh" "$env_name" >"$work/auth.out" 2>&1 || rc=$?
  echo "$rc"
}
auth_values=(BETTER_AUTH_SECRET="$auth_secret" BETTER_AUTH_API_KEY=k)
auth_prod_values=("${auth_values[@]}" GH_APP_ID=1 GH_APP_SLUG=s GH_APP_PRIVATE_KEY=p GH_APP_WEBHOOK_SECRET=w
  GH_APP_CLIENT_ID=c GH_APP_CLIENT_SECRET=x)
check "assert-auth-config.sh: staging with Better Auth secrets accepted, Google optional" \
  test "$(auth_cfg staging "${auth_values[@]}")" = 0
check "assert-auth-config.sh: production with its own GitHub App accepted" \
  test "$(auth_cfg production "${auth_prod_values[@]}")" = 0
auth_missing() { # each required value missing in turn: refused and named
  local v kv kept
  for v in BETTER_AUTH_SECRET GH_APP_ID GH_APP_SLUG GH_APP_PRIVATE_KEY GH_APP_WEBHOOK_SECRET \
    GH_APP_CLIENT_ID GH_APP_CLIENT_SECRET; do
    kept=()
    for kv in "${auth_prod_values[@]}"; do [[ $kv == "$v="* ]] || kept+=("$kv"); done
    [[ $(auth_cfg production "${kept[@]}") == 1 ]] && grep -Fq "$v is not set" "$work/auth.out" || return 1
  done
}
check "assert-auth-config.sh: production with any required value missing refused, value named" auth_missing
auth_short_secret() {
  [[ $(auth_cfg staging BETTER_AUTH_SECRET=SHORTVALUE BETTER_AUTH_API_KEY=k) == 1 ]] &&
    grep -Fq 'shorter than 32 characters' "$work/auth.out" && ! grep -Fq SHORTVALUE "$work/auth.out"
}
check "assert-auth-config.sh: short secret refused, value never printed" auth_short_secret
auth_prod_resend=(BETTER_AUTH_SECRET="$auth_secret" GH_APP_ID=1 GH_APP_SLUG=s GH_APP_PRIVATE_KEY=p GH_APP_WEBHOOK_SECRET=w
  GH_APP_CLIENT_ID=c GH_APP_CLIENT_SECRET=x RESEND_API_KEY=r)
auth_email_backend() { # Resend or Better Auth Infrastructure: at least one; production Resend needs its DKIM key
  [[ $(auth_cfg staging BETTER_AUTH_SECRET="$auth_secret") == 1 ]] &&
    grep -Fq 'neither RESEND_API_KEY' "$work/auth.out" &&
    [[ $(auth_cfg production "${auth_prod_resend[@]}" RESEND_DKIM_PUBLIC_KEY=p=abc) == 0 ]] &&
    [[ $(auth_cfg production "${auth_prod_resend[@]}") == 1 ]] &&
    grep -Fq 'RESEND_DKIM_PUBLIC_KEY is not set' "$work/auth.out" &&
    [[ $(auth_cfg production "${auth_prod_resend[@]}" RESEND_DKIM_PUBLIC_KEY=abc) == 1 ]] &&
    grep -Fq 'starting with "p="' "$work/auth.out"
}
check "assert-auth-config.sh: Resend or Better Auth email required, production Resend needs its DKIM key" auth_email_backend
auth_staging_resend() { # staging sends from the production domain: no DKIM value, no warning
  [[ $(auth_cfg staging BETTER_AUTH_SECRET="$auth_secret" RESEND_API_KEY=r) == 0 ]] && ! grep -Fq '::' "$work/auth.out"
}
check "assert-auth-config.sh: staging with Resend needs no DKIM value" auth_staging_resend
auth_better_auth_only_warns() {
  [[ $(auth_cfg staging "${auth_values[@]}") == 0 ]] && grep -Fq '::warning' "$work/auth.out" &&
    grep -Fq 'RESEND_API_KEY is not set' "$work/auth.out"
}
check "assert-auth-config.sh: Better Auth Infrastructure alone only warns" auth_better_auth_only_warns
# AUTH_CHECK_LIVE=1: SMTP login against a local fake relay (accepts one key, refuses any other),
# through a curl wrapper that records its arguments.
auth_live_bin=$work/auth-live-bin
mkdir -p "$auth_live_bin"
auth_real_curl=$(command -v curl)
cat >"$auth_live_bin/curl" <<FAKE
#!/usr/bin/env bash
printf '%s\n' "\$@" >"\$FAKE_CURL_LOG"
exec "$auth_real_curl" "\$@"
FAKE
chmod +x "$auth_live_bin/curl"
cat >"$work/fake-smtp.py" <<'PY3'
import base64, socket, sys
good, port_file = sys.argv[1], sys.argv[2]
srv = socket.socket()
srv.bind(("127.0.0.1", 0))
srv.listen()
open(port_file, "w").write(str(srv.getsockname()[1]))
while True:
    c, _ = srv.accept()
    f = c.makefile("rwb")
    def w(line):
        f.write(line.encode() + b"\r\n"); f.flush()
    w("220 fake relay")
    while True:
        line = f.readline().decode().strip()
        if not line:
            break
        cmd = line.split(" ")[0].upper()
        if cmd == "EHLO":
            w("250-fake"); w("250 AUTH PLAIN LOGIN")
        elif cmd == "AUTH":
            parts = line.split(" ")
            if len(parts) > 2:
                data = parts[2]
            else:
                w("334 "); data = f.readline().decode().strip()
            w("235 ok" if base64.b64decode(data).split(b"\0")[-1].decode() == good else "535 Authentication credentials invalid")
        elif cmd == "NOOP":
            w("250 ok")
        elif cmd == "QUIT":
            w("221 bye"); break
        else:
            w("502 not here")
    c.close()
PY3
python3 "$work/fake-smtp.py" 're_live"key\x' "$work/fake-smtp.port" >/dev/null 2>&1 &
auth_smtp_pid=$!
for _ in $(seq 50); do [[ -s $work/fake-smtp.port ]] && break; sleep 0.1; done
auth_smtp_url=smtp://127.0.0.1:$(cat "$work/fake-smtp.port" 2>/dev/null)
auth_live() { # <key> [url]: exit code of a live staging check through the curl wrapper
  local rc=0
  env -i PATH="$auth_live_bin:$PATH" FAKE_CURL_LOG="$work/auth-curl.argv" AUTH_CHECK_LIVE=1 \
    RESEND_SMTP_URL="${2:-$auth_smtp_url}" BETTER_AUTH_SECRET="$auth_secret" RESEND_API_KEY="$1" \
    bash "$root/infra/scripts/assert-auth-config.sh" staging >"$work/auth.out" 2>&1 || rc=$?
  echo "$rc"
}
auth_live_accepted() {
  [[ $(auth_live 're_live"key\x') == 0 ]] && grep -Fq 'Resend accepts RESEND_API_KEY' "$work/auth.out" &&
    grep -Fxq NOOP "$work/auth-curl.argv" && ! grep -Fq re_live "$work/auth-curl.argv"
}
check "assert-auth-config.sh: live check, Resend key accepted at SMTP login (NOOP, nothing sent), key never in argv" auth_live_accepted
auth_live_refused() {
  [[ $(auth_live re_refusedvalue) == 1 ]] && grep -Fq 'refused by Resend at SMTP login' "$work/auth.out" &&
    ! grep -Fq re_refusedvalue "$work/auth.out" && ! grep -Fq re_refusedvalue "$work/auth-curl.argv"
}
check "assert-auth-config.sh: live check, refused Resend key fails, value never printed" auth_live_refused
auth_live_unreachable() {
  [[ $(auth_live re_any smtp://127.0.0.1:1) == 0 ]] && grep -Fq '::warning' "$work/auth.out" &&
    grep -Fq 'Could not reach the Resend SMTP relay' "$work/auth.out"
}
check "assert-auth-config.sh: live check, relay unreachable only warns" auth_live_unreachable
check "assert-auth-config.sh: without AUTH_CHECK_LIVE no network call" \
  test "$(rm -f "$work/auth-curl.argv"; auth_cfg staging PATH="$auth_live_bin:$PATH" FAKE_CURL_LOG="$work/auth-curl.argv" BETTER_AUTH_SECRET="$auth_secret" RESEND_API_KEY=r; [[ -e $work/auth-curl.argv ]] && echo called)" = 0
kill "$auth_smtp_pid" 2>/dev/null || true
wait "$auth_smtp_pid" 2>/dev/null || true
auth_google_pair() {
  [[ $(auth_cfg staging "${auth_values[@]}" GOOGLE_CLIENT_ID=g) == 1 ]] &&
    [[ $(auth_cfg staging "${auth_values[@]}" GOOGLE_CLIENT_SECRET=g) == 1 ]] &&
    [[ $(auth_cfg staging "${auth_values[@]}" GOOGLE_CLIENT_ID=g GOOGLE_CLIENT_SECRET=g) == 0 ]]
}
check "assert-auth-config.sh: Google client ID and secret only together" auth_google_pair
auth_github_oauth_pair() {
  [[ $(auth_cfg staging "${auth_values[@]}" GITHUB_OAUTH_CLIENT_ID=g) == 1 ]] &&
    [[ $(auth_cfg staging "${auth_values[@]}" GITHUB_OAUTH_CLIENT_SECRET=g) == 1 ]] &&
    [[ $(auth_cfg staging "${auth_values[@]}" GITHUB_OAUTH_CLIENT_ID=g GITHUB_OAUTH_CLIENT_SECRET=g) == 0 ]]
}
check "assert-auth-config.sh: GitHub OAuth client ID and secret only together" auth_github_oauth_pair
auth_names_plan_env() {
  [[ $(auth_cfg staging AUTH_GITHUB_ENVIRONMENT=custom-env) == 1 ]] &&
    grep -Fq 'in the GitHub environment "custom-env"' "$work/auth.out"
}
check "assert-auth-config.sh: failure names the GitHub environment given (custom-env)" auth_names_plan_env
check "assert-auth-config.sh: unknown environment refused" test "$(auth_cfg stress "${auth_values[@]}")" = 64
workflows_pinned() {
  local f
  for f in "$wf/infra-ci.yml" "$wf/cd-saas.yml"; do
    ! grep -E '^\s*-?\s*uses:' "$f" | grep -vE 'uses: [^@]+@[0-9a-f]{40}( |$)' || return 1
    [[ $(grep -c 'uses: actions/checkout@' "$f") == $(grep -c 'persist-credentials: false' "$f") ]] || return 1
  done
}
check "infra-ci and cd-saas: actions pinned to 40-char SHAs, persist-credentials: false" workflows_pinned
check "infra-ci.yml: plan matrix has apex-bridge, staging, prod" \
  grep -Fq 'root: [apex-bridge, staging, prod]' "$wf/infra-ci.yml"
infra_ci_direct_plan_environments() {
  grep -Fq "environment: \${{ matrix.root == 'prod' && 'production' || matrix.root == 'staging' && 'staging' || '' }}" "$wf/infra-ci.yml" &&
    ! grep -Eq 'staging-[[:alnum:]_-]+|production-[[:alnum:]_-]+' "$wf/infra-ci.yml"
}
check "infra-ci.yml: plans directly against staging and production environments" infra_ci_direct_plan_environments
# shellcheck disable=SC2016 # literal GitHub expressions
apex_mode_dispatch_only() { # choice input defaulting to keep, read by the plan step and the apply job
  grep -Fq 'options: [none, apex-bridge]' "$wf/infra-ci.yml" &&
    grep -Fq 'options: [keep, pages, railway]' "$wf/infra-ci.yml" &&
    grep -Fxq '        default: keep' < <(grep -A4 '^      apex_mode:$' "$wf/infra-ci.yml") &&
    test "$(sed -n '/^  apply-apex-bridge:$/,$p' "$wf/infra-ci.yml" | grep -c 'inputs.apex_mode')" = 2 &&
    test "$(grep -c 'inputs.apex_mode' "$wf/infra-ci.yml")" = 3 &&
    test "$(grep -c 'REQUESTED_APEX_MODE: ${{ inputs.apex_mode }}' "$wf/infra-ci.yml")" = 2 &&
    test "$(grep -c 'bash infra/scripts/apex-position.sh --export)' "$wf/infra-ci.yml")" = 2 &&
    ! grep -Fq 'TF_VAR_apex_mode:' "$wf/infra-ci.yml"
}
# The real `if:` of apply-apex-bridge, evaluated: main and dispatch only; pages (rollback) runs even
# when verify failed, railway needs a green verify; nothing runs on a PR, a push or another branch.
apex_bridge_apply_condition() {
  python3 - "$wf/infra-ci.yml" <<'PY2'
import json, re, subprocess, sys
try:
    import yaml
    wf = yaml.safe_load(open(sys.argv[1], encoding="utf-8"))
except ImportError:
    wf = json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", sys.argv[1]], text=True))
job = wf["jobs"]["apply-apex-bridge"]
expr = job["if"]
def run(ctx):
    py = re.sub(r"'[^']*'|[A-Za-z_][\w-]*(?:\.[\w-]+)+(?!\()",
                lambda m: m.group(0) if m.group(0).startswith("'") else "ctx(%r)" % m.group(0), expr)
    py = py.replace("!cancelled()", " not CANCELLED ").replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"!(?!=)", " not ", py)
    return bool(eval(py, {"ctx": lambda k: ctx.get(k, ""), "CANCELLED": ctx.get("CANCELLED", False)}))
base = {"github.event_name": "workflow_dispatch", "inputs.apply": "apex-bridge",
        "github.ref": "refs/heads/main", "needs.verify.result": "success"}
cases = [
    ({}, "pages", True), ({}, "railway", True),
    ({"needs.verify.result": "failure"}, "pages", True),
    ({"needs.verify.result": "failure"}, "railway", False),
    ({"needs.verify.result": "skipped"}, "railway", False),
    ({"CANCELLED": True}, "pages", False),
    ({"github.ref": "refs/heads/feature"}, "pages", False),
    ({"github.event_name": "push"}, "pages", False),
    ({"github.event_name": "pull_request"}, "railway", False),
    ({"inputs.apply": "oss-demo"}, "pages", False),
]
bad = [(c, m) for c, m, want in cases if run({**base, **c, "inputs.apex_mode": m}) != want]
sys.exit(1 if bad or job.get("needs") not in (["verify"], "verify") else 0)
PY2
}
# The plan guard runs on the saved plan between plan and apply, and a refusal stops the job.
apex_bridge_guard_before_apply() {
  local body g a
  body=$(sed -n '/^  apply-apex-bridge:$/,$p' "$wf/infra-ci.yml")
  g=$(grep -n 'infra/scripts/apex-plan-guard.sh plan.json' <<<"$body" | head -n1 | cut -d: -f1)
  a=$(grep -n 'apply .*apply.bin' <<<"$body" | head -n1 | cut -d: -f1)
  [[ -n $g && -n $a && $g -lt $a ]] && grep -Fq 'show -json apply.bin > plan.json' <<<"$body"
}
# Pointing the apex at Railway: the go / no-go probe runs first and a no go stops the job.
# shellcheck disable=SC2016 # literal shell text of the workflow
apex_bridge_probe_before_plan() {
  local body p t
  body=$(sed -n '/^  apply-apex-bridge:$/,$p' "$wf/infra-ci.yml")
  p=$(grep -n 'bash infra/scripts/apex-cutover-probe.sh' <<<"$body" | head -n1 | cut -d: -f1)
  t=$(grep -n 'plan -input=false' <<<"$body" | head -n1 | cut -d: -f1)
  [[ -n $p && -n $t && $p -lt $t ]] && grep -Fq 'if [[ $TF_VAR_apex_mode == railway ]]; then' <<<"$body" &&
    grep -Fq 'no go, nothing applied' <<<"$body"
}
check "infra-ci.yml: apply-apex-bridge condition (main + dispatch; pages despite a failed verify)" apex_bridge_apply_condition
check "infra-ci.yml: apex_mode dispatch input (default keep) read by the apex-bridge plan and apply only" apex_mode_dispatch_only
check "infra-ci.yml: plan guard runs between plan and apply" apex_bridge_guard_before_apply
check "infra-ci.yml: go / no-go probe runs before a railway plan and stops on no go" apex_bridge_probe_before_plan
# verify-production: reading the apex position and recording the deployed-commit marker never fail
# the job (rollback-production runs on its failure), and an unreadable position reaches the web
# check as an empty APEX_MODE.
# shellcheck disable=SC2016 # literal GitHub expression
verify_production_position_never_fails() {
  python3 - "$wf/cd-saas.yml" <<'PY2'
import json, subprocess, sys
try:
    import yaml
    wf = yaml.safe_load(open(sys.argv[1], encoding="utf-8"))
except ImportError:
    wf = json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", sys.argv[1]], text=True))
steps = wf["jobs"]["verify-production"]["steps"]
i = next(k for k, s in enumerate(steps) if s.get("id") == "apex_tofu")
reading = steps[i:i + 3]
marker = [
    s for s in steps
    if s.get("id") == "marker"
    or (str(s.get("uses", "")).startswith("actions/upload-artifact@")
        and (s.get("with") or {}).get("name") == "deployed-saas-production")
]
web_i = next(k for k, s in enumerate(steps) if s.get("name") == "Web app smoke check")
web = steps[web_i]
marker_idx = [k for k, s in enumerate(steps) if s in marker]
ok = (len(marker) == 2
      and len(marker_idx) == 2
      and min(marker_idx) > web_i
      and steps[marker_idx[0]].get("id") == "marker"
      and all(s.get("continue-on-error") is True for s in reading)
      and all(s.get("continue-on-error") is True for s in marker)
      and reading[2].get("id") == "apex"
      and web["env"]["APEX_MODE"] == "${{ steps.apex.outcome == 'success' && steps.apex.outputs.apex_mode || '' }}"
      and "continue-on-error" not in web
      and all("continue-on-error" not in s for s in steps if s not in reading and s not in marker))
sys.exit(0 if ok else 1)
PY2
}
check "cd-saas.yml: verify-production never fails on the apex position read or marker upload, only on the checks" verify_production_position_never_fails

fi

if [[ $dry_run_group == A4 ]]; then
# The later checks consume the first-deployment plans created in this worker.
wf=$root/.github/workflows
fake_bin=$work/fake-bin
mkdir -p "$fake_bin"
# ---------------------------------------------------------------- 12. first deployment ordering
# The gateway's /ready health check needs the OIDC issuer, which is the web app. Proved on the real
# staging and prod roots (local state): the gateway waits for the web service, and the web service
# waits for nothing from the gateway.
echo "== 12. first deployment: the web app (OIDC issuer) before the gateway"
first_deploy_root() { # <staging|prod>: copy of the root with a local backend
  local env=$1 dir=$work/first-deploy-$1 f
  mkdir -p "$dir"
  for f in "$root/infra/envs/$env"/*.tf; do
    [[ $(basename "$f") == backend.tf ]] && continue
    sed "s#\"../../modules/#\"$root/infra/modules/#" "$f" >"$dir/$(basename "$f")"
  done
  cp "$root/infra/envs/$env/.terraform.lock.hcl" "$dir/"
  jq -n --arg cf "$CLOUDFLARE_API_URL" '{
    cloudflare_api_url: $cf, cloudflare_api_token: "dry-run-token-0000000000000000000000000000",
    cloudflare_zone_id: "0123456789abcdef0123456789abcdef", railway_token: "dry-run", manage_github: false,
    gateway_image: "ghcr.io/gitfacet/gitfacet-gateway-saas@sha256:1111111111111111111111111111111111111111111111111111111111111111",
    web_image: "ghcr.io/gitfacet/gitfacet-web@sha256:2222222222222222222222222222222222222222222222222222222222222222",
    ghcr_pull_username: "dry-run", ghcr_pull_token: "dry-run",
    better_auth_secret: "dry-run-dry-run-dry-run-dry-run-00", better_auth_api_key: "dry-run",
    github_storage_mode: "github", github_storage_app_id: "storage-canary-app-id",
    github_storage_app_private_key: "storage-canary-pem-key", github_storage_org: "storage-org",
    github_storage_installation_id: "123", github_storage_pool: "storage-pool",
    github_storage_mutation_concurrency: "2", github_storage_mutation_min_interval_ms: "50",
    github_storage_max_retries: "4",
    github_app: {id: "1", slug: "dry-run", private_key: "k", webhook_secret: "w", client_id: "c", client_secret: "s"}
  }' >"$dir/dry.tfvars.json"
  echo "$dir"
}
graph_order_ok() { # <dot file>
  python3 - "$1" <<'PY2'
import collections, re, sys
edges = collections.defaultdict(set)
for a, b in re.findall(r'"([^"]+)" -> "([^"]+)"', open(sys.argv[1], encoding="utf-8").read()):
    edges[a].add(b)
def reach(src):
    seen, todo = set(), [src]
    while todo:
        for m in edges.get(todo.pop(), ()):
            if m not in seen:
                seen.add(m)
                todo.append(m)
    return seen
gateway = "[root] module.railway.railway_service.gateway (expand)"
web = "[root] module.railway.railway_service.web (expand)"
ok = gateway in edges and web in edges
ok = ok and web in reach(gateway)       # the gateway waits for its issuer
ok = ok and gateway not in reach(web)   # and the web app never waits for the gateway
sys.exit(0 if ok else 1)
PY2
}
for env in staging prod; do
  dir=$(first_deploy_root "$env")
  ft() { "$tofu_bin" -chdir="$dir" "$@" -no-color >>"$work/tofu.log" 2>&1; }
  check "$env: tofu init (local state)" ft init -input=false -lockfile=readonly
  graph_plan() { "$tofu_bin" -chdir="$dir" graph -type=plan -var-file=dry.tfvars.json >"$dir/graph.dot" 2>>"$work/tofu.log"; }
  check "$env: tofu graph succeeds" graph_plan
  check "$env: gateway depends on the web service, not the reverse" graph_order_ok "$dir/graph.dot"
done

# ---------------------------------------------------------------- 13. OIDC issuer wait
echo "== 13. oidc-issuer-wait.sh"
wait_sh=$root/infra/scripts/oidc-issuer-wait.sh
iss_dir=$work/issuer
mkdir -p "$iss_dir/www/.well-known" "$iss_dir/bad/.well-known"
start_issuer_server() {
  local directory=$1 ready=$2
  exec python3 - "$directory" "$ready" <<'PY3'
import http.server
import pathlib
import sys
from socketserver import ThreadingMixIn

directory = pathlib.Path(sys.argv[1])
ready = pathlib.Path(sys.argv[2])

class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=str(directory), **kwargs)
    def log_message(self, *_args):
        pass

class ThreadingHTTPServer(ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True

server = ThreadingHTTPServer(("127.0.0.1", 0), QuietHandler)
ready.write_text(str(server.server_port), encoding="ascii")
server.serve_forever()
PY3
}
iss_ready=$iss_dir/issuer.port
bad_ready=$iss_dir/bad.port
start_issuer_server "$iss_dir/www" "$iss_ready" &
iss_pid=$!
start_issuer_server "$iss_dir/bad" "$bad_ready" &
bad_pid=$!
for _ in $(seq 1 50); do [[ -s $iss_ready && -s $bad_ready ]] && break; sleep 0.1; done
iss_port=$(cat "$iss_ready")
bad_port=$(cat "$bad_ready")
issuer=http://127.0.0.1:$iss_port
jq -n --arg i "$issuer" '{issuer: $i, jwks_uri: ($i + "/jwks.json")}' >"$iss_dir/www/.well-known/openid-configuration"
echo '{"keys": []}' >"$iss_dir/www/jwks.json"
jq -n '{issuer: "https://someone-else.test", jwks_uri: "https://someone-else.test/jwks"}' >"$iss_dir/bad/.well-known/openid-configuration"
# Variants served by the same server under sub-paths: an advertised trailing slash, an http jwks_uri.
mkdir -p "$iss_dir/www/slash/.well-known" "$iss_dir/www/httpkeys/.well-known"
jq -n --arg i "$issuer" '{issuer: ($i + "/slash/"), jwks_uri: ($i + "/jwks.json")}' >"$iss_dir/www/slash/.well-known/openid-configuration"
jq -n --arg i "$issuer" '{issuer: ($i + "/httpkeys"), jwks_uri: ($i + "/jwks.json")}' >"$iss_dir/www/httpkeys/.well-known/openid-configuration"
for _ in $(seq 1 50); do curl -sf "$issuer/jwks.json" >/dev/null 2>&1 && break; sleep 0.1; done
wait_ok() { OIDC_WAIT_ALLOW_HTTP=1 OIDC_WAIT_ALLOW_HTTP_JWKS=1 OIDC_WAIT_INTERVAL=1 bash "$wait_sh" "$@" >>"$work/issuer.log" 2>&1; }
check "issuer answering: ready" wait_ok "$issuer" 5
check "configured issuer with a trailing slash: read as the gateway reads it, ready" wait_ok "$issuer/" 5
leading_zero_ok() { # "09" is not valid octal: bash arithmetic would report "value too great for base"
  local out
  out=$(OIDC_WAIT_ALLOW_HTTP=1 OIDC_WAIT_ALLOW_HTTP_JWKS=1 OIDC_WAIT_INTERVAL=01 bash "$wait_sh" "$issuer" 09 2>&1) &&
    ! grep -q 'value too great\|syntax error' <<<"$out"
}
check "timeout and interval with a leading zero (09, 01) read as decimal: ready, no arithmetic error" leading_zero_ok
rc=0
wait_ok "$issuer/slash" 2 || rc=$?
check "issuer advertised with a trailing slash: refused (rc=$rc)" test "$rc" = 1
rc=0
OIDC_WAIT_ALLOW_HTTP=1 OIDC_WAIT_INTERVAL=1 bash "$wait_sh" "$issuer/httpkeys" 2 >"$work/issuer-http-jwks.log" 2>&1 || rc=$?
check "jwks_uri not https: refused (rc=$rc)" test "$rc" = 1
check "jwks_uri not https: reason given" grep -Fq 'jwks_uri is not https' "$work/issuer-http-jwks.log"
rc=0
wait_ok "$issuer" 1x || rc=$?
check "non-numeric timeout: usage error (rc=$rc)" test "$rc" = 64
rc=0
wait_ok "http://127.0.0.1:$bad_port" 2 || rc=$?
check "issuer advertising another name: timeout (rc=$rc)" test "$rc" = 1
start=$(date +%s)
rc=0
out=$(GITHUB_ACTIONS=true GITHUB_RUN_ID=42 GITHUB_REPOSITORY=o/r OIDC_WAIT_ALLOW_HTTP=1 OIDC_WAIT_INTERVAL=1 \
  bash "$wait_sh" http://127.0.0.1:1 3 2>&1) || rc=$?
check "issuer unreachable: exit 1 (rc=$rc), bounded wait" test "$rc" = 1 -a "$(($(date +%s) - start))" -le 20
check "timeout message: GitHub error annotation with the resume command" \
  grep -Fq '::error title=OIDC issuer not ready::' <<<"$out"
check "timeout message: resume command" grep -Fq 'gh run rerun 42 --failed --repo o/r' <<<"$out"
check "timeout message: names the bootstrap verify command" \
  grep -Fq 'web application' <<<"$out"
out=$(OIDC_WAIT_ALLOW_HTTP=1 OIDC_WAIT_INTERVAL=1 bash "$wait_sh" http://127.0.0.1:1 1 production 2>&1) || true
check "timeout message: the <env> argument names the environment to verify" \
  grep -Fq 'production' <<<"$out"
rc=0
bash "$wait_sh" http://127.0.0.1:1 1 >/dev/null 2>&1 || rc=$?
check "plain http issuer refused outside tests (rc=$rc)" test "$rc" = 64
kill "$iss_pid" "$bad_pid" 2>/dev/null || true
wait "$iss_pid" "$bad_pid" 2>/dev/null || true

# ---------------------------------------------------------------- 14. cd-saas gating
# Evaluates the real `if:` conditions of cd-saas.yml under several scenarios and checks which
# jobs run: production only after a SUCCESSFUL two-tenant E2E and PROD_INFRA_ENABLED == true,
# the E2E only when STAGING_E2E_ENABLED == true, rollbacks only after a real change.
echo "== 14. cd-saas.yml: job gating"
if ! python3 -c 'import yaml' 2>/dev/null && ! command -v ruby >/dev/null; then
  echo "SKIP   cd-saas gating: neither PyYAML nor ruby available to read YAML"
else
  gating_out=$(python3 - "$wf/cd-saas.yml" <<'PY2'
import json, pathlib, re, subprocess, sys

def load_yaml(path):
    def normalize_on(workflow):
        for alias in (True, "true"):
            if alias in workflow:
                workflow["on"] = workflow.pop(alias)
        return workflow

    try:
        import yaml
        return normalize_on(yaml.safe_load(open(path, encoding="utf-8")))
    except ImportError:
        return normalize_on(json.loads(subprocess.check_output(
            ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", path], text=True)))

wf = load_yaml(sys.argv[1])
jobs = wf["jobs"]
order = list(jobs)  # declaration order is topological in this file

# SaaS gateway and web images build in parallel after the same gate. Each job owns one image,
# pushes it, and verifies that GHCR kept it private. Production promotes both staging digests and
# never rebuilds the web image.
build = jobs.get("build", {})
build_web = jobs.get("build-web", {})
if not build_web:
    failures = ["cd-saas.yml: missing parallel build-web job"]
else:
    build_if = str(build.get("if") or "")
    web_if = str(build_web.get("if") or "")
    if build.get("needs") != ["gate"] or build_web.get("needs") != ["gate"]:
        failures = ["cd-saas.yml: build and build-web must both need gate"]
    elif build_if != web_if:
        failures = ["cd-saas.yml: build and build-web must use the same if condition"]
    else:
        failures = []
    expected_runner = "${{ vars.GITFACET_CD_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}"
    if build.get("runs-on") != expected_runner or build_web.get("runs-on") != expected_runner:
        failures.append("cd-saas.yml: build and build-web must run on the configurable CD runner")
    if build.get("outputs", {}).get("gateway_image") != "${{ steps.push.outputs.gateway_image }}" or \
       "web_image" in build.get("outputs", {}):
        failures.append("cd-saas.yml: build must output only gateway_image")
    if build_web.get("outputs", {}).get("web_image") != "${{ steps.push.outputs.web_image }}" or \
       "gateway_image" in build_web.get("outputs", {}):
        failures.append("cd-saas.yml: build-web must output only web_image")
    build_text = "\n".join(str(s.get("run", "")) + "\n" + str(s.get("name", "")) for s in build.get("steps", []))
    web_text = "\n".join(str(s.get("run", "")) + "\n" + str(s.get("name", "")) for s in build_web.get("steps", []))
    if 'ghcr-assert-private.sh "$GATEWAY_REPO"' not in build_text or 'ghcr-assert-private.sh "$WEB_REPO"' in build_text:
        failures.append("cd-saas.yml: build must push and assert only the private gateway image")
    if 'ghcr-assert-private.sh "$WEB_REPO"' not in web_text:
        failures.append("cd-saas.yml: build-web must assert the private web image")
    build_steps = json.dumps(build.get("steps", []))
    web_steps = json.dumps(build_web.get("steps", []))
    if 'scope=git-acl-dist' not in build_steps or 'scope=gitfacet-gateway-saas' not in build_steps:
        failures.append("cd-saas.yml: gateway build must read both GHA cache scopes")
    if 'scope=gitfacet-web' not in web_steps or 'scope=gitfacet-gateway-saas' in web_steps:
        failures.append("cd-saas.yml: web build must use its own GHA cache scope")

staging = jobs.get("deploy-staging", {})
staging_needs = staging.get("needs", [])
if not all(n in staging_needs for n in ("gate", "build", "build-web")):
    failures.append("cd-saas.yml: deploy-staging must need gate, build, and build-web")
if "needs.build-web.result == 'success'" not in str(staging.get("if") or ""):
    failures.append("cd-saas.yml: deploy-staging must require build-web on workflow_run")
staging_images = next((s for s in staging.get("steps", []) if s.get("id") == "images"), {})
if (staging_images.get("env", {}) or {}).get("BUILT_GW") != "${{ needs.build.outputs.gateway_image }}" or \
   (staging_images.get("env", {}) or {}).get("BUILT_WEB") != "${{ needs.build-web.outputs.web_image }}":
    failures.append("cd-saas.yml: deploy-staging must consume both parallel build outputs")

production = jobs.get("deploy-production", {})
production_text = "\n".join(str(s.get("run", "")) + "\n" + str(s.get("name", "")) + "\n" + str(s.get("uses", "")) for s in production.get("steps", []))
if "docker/build-push-action@" in production_text or "docker/setup-buildx-action@" in production_text:
    failures.append("cd-saas.yml: deploy-production must not rebuild or publish the web image")
prod_images = next((s for s in production.get("steps", []) if s.get("id") == "images"), {})
prod_image_env = prod_images.get("env", {}) or {}
if prod_image_env.get("STAGED_GW") != "${{ needs.deploy-staging.outputs.gateway_image }}" or \
   prod_image_env.get("STAGED_WEB") != "${{ needs.deploy-staging.outputs.web_image }}":
    failures.append("cd-saas.yml: deploy-production must promote both staging image outputs")
if "${{ inputs.gateway_image }}" not in str(prod_image_env.get("IN_GW")) or \
   "${{ inputs.web_image_production }}" not in str(prod_image_env.get("IN_WEB")):
    failures.append("cd-saas.yml: production manual image inputs must remain available")
for job_name in ("deploy-staging", "deploy-production"):
    job = jobs.get(job_name, {})
    tofu_steps = [s for s in job.get("steps", [])
                  if "tofu -chdir" in str(s.get("run", "")) or
                  "untaint-railway-services.sh" in str(s.get("run", "")) or
                  "railway-prepare-apply.sh" in str(s.get("run", ""))]
    if not tofu_steps or any((s.get("env", {}) or {}).get("TF_PLUGIN_CACHE_DIR") != "${{ runner.temp }}/tf-plugin-cache" for s in tofu_steps):
        failures.append("cd-saas.yml: %s must set TF_PLUGIN_CACHE_DIR on every OpenTofu step" % job_name)
    cache_steps = [s for s in job.get("steps", []) if str(s.get("uses", "")).startswith("actions/cache@")]
    if not cache_steps or "infra/**/.terraform.lock.hcl" not in str(cache_steps[0].get("with", {}).get("key", "")):
        failures.append("cd-saas.yml: %s must cache OpenTofu providers by lockfiles" % job_name)

live_path = pathlib.Path(sys.argv[1]).with_name("cd-e2e-live.yml")
try:
    if not live_path.is_file():
        raise FileNotFoundError(live_path)
    live = load_yaml(str(live_path))
except FileNotFoundError:
    live = None
    failures.append("cd-e2e-live.yml: workflow file is missing")
if live:
    if live.get("on")["workflow_run"].get("workflows") != ["ci"]:
        failures.append("cd-e2e-live.yml: must follow ci")
    build = next((s for s in live["jobs"]["live"]["steps"] if str(s.get("uses", "")).startswith("docker/build-push-action@")), {})
    cache = str(build.get("with", {}).get("cache-from", ""))
    if "scope=git-acl-dist" not in cache or "scope=gitfacet-gateway-saas" not in cache:
        failures.append("cd-e2e-live.yml: live build must read both GHA cache scopes")
    if "scope=git-acl-dist" not in str(build.get("with", {}).get("cache-to", "")):
        failures.append("cd-e2e-live.yml: live build must write the git-acl-dist scope")

def needs(j):
    n = jobs[j].get("needs", [])
    return [n] if isinstance(n, str) else n

def evaluate(expr, ctx):
    expr = expr.strip()
    if expr.startswith("${{") and expr.endswith("}}"):
        expr = expr[3:-2]
    def ref(m):
        return "ctx(%r)" % m.group(0)
    py = re.sub(r"'[^']*'|[A-Za-z_][\w-]*(?:\.[\w-]+)+(?!\()", lambda m: m.group(0) if m.group(0).startswith("'") else ref(m), expr)
    py = py.replace("always()", "True").replace("!cancelled()", "!CANCELLED").replace("cancelled()", "CANCELLED")
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"!(?!=)", " not ", py)
    return bool(eval(py, {"ctx": lambda k: ctx.get(k, ""), "CANCELLED": ctx.get("CANCELLED", False)}))

STATUS_FUNCTIONS = ("always()", "cancelled()", "success()", "failure()")

def run(scenario):
    # GitHub semantics: without a status function, `if:` implies success() (every needed job
    # succeeded and the run is not cancelled); with one, only the expression decides.
    ctx = dict(scenario["ctx"])
    result = {}
    for j in order:
        cond = jobs[j].get("if")
        deps = needs(j)
        if cond is None or not any(f in str(cond) for f in STATUS_FUNCTIONS):
            ok = (all(result[d] == "success" for d in deps) and not ctx.get("CANCELLED")
                  and (cond is None or evaluate(str(cond), ctx)))
        else:
            ok = evaluate(str(cond), ctx)
        result[j] = scenario.get("outcome", {}).get(j, "success") if ok else "skipped"
        ctx["needs.%s.result" % j] = result[j]
        for k, v in scenario.get("outputs", {}).get(j, {}).items():
            ctx["needs.%s.outputs.%s" % (j, k)] = v
        if j == "gate":
            enabled = ctx.get("vars.SAAS_CD_ENABLED") == "true"
            ctx["needs.gate.outputs.enabled"] = "true" if enabled else "false"
            ctx["needs.gate.outputs.changed"] = ctx.get("gate.changed", "true" if enabled else "false")
        if j == scenario.get("cancel_after"):
            ctx["CANCELLED"] = True  # the run is cancelled once this job has finished
    return result

push = {"github.event_name": "workflow_run", "github.event.workflow_run.conclusion": "success",
        "github.event.workflow_run.event": "push", "github.event.workflow_run.head_branch": "main",
        "github.event.workflow_run.head_repository.full_name": "gitfacet/gitfacet",
        "github.repository": "gitfacet/gitfacet", "vars.SAAS_CD_ENABLED": "true"}
started = {"deploy-staging": {"apply_started": "true"}, "deploy-production": {"apply_started": "true"}}
prod_jobs = [j for j in order if jobs[j].get("environment") == "production"]
failures = globals().get("failures", [])
def expect(name, scenario, want):
    got = run(scenario)
    for j, w in want.items():
        if j not in got:
            failures.append("%s: job %s missing" % (name, j))
        elif (got[j] != "skipped") != w:
            failures.append("%s: %s %s" % (name, j, "should run" if w else "should be skipped"))
none_prod = {j: False for j in prod_jobs}

if sorted(prod_jobs) != ["deploy-production", "rollback-production", "verify-production"]:
    failures.append("unexpected jobs in the production environment: %s" % prod_jobs)
expect("first run, E2E and prod off", {"ctx": push, "outputs": started},
       {"build": True, "deploy-staging": True, "smoke-staging": True, "e2e-staging": False, "rollback-staging": False, **none_prod})
expect("prod on, E2E off: smoke-staging is enough", {"ctx": {**push, "vars.PROD_INFRA_ENABLED": "true"}, "outputs": started},
       {"e2e-staging": False, "deploy-production": True, "verify-production": True, "rollback-production": False})
expect("prod on, E2E off, smoke failed", {"ctx": {**push, "vars.PROD_INFRA_ENABLED": "true"},
       "outcome": {"smoke-staging": "failure"}, "outputs": started},
       {"e2e-staging": False, "rollback-staging": True, **none_prod})
expect("prod on, E2E on, E2E cancelled", {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true"},
       "outcome": {"e2e-staging": "cancelled"}, "outputs": started}, none_prod)
expect("E2E succeeded, prod off", {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true"}, "outputs": started},
       {"e2e-staging": True, **none_prod})
expect("E2E failed, prod on", {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true"},
       "outcome": {"e2e-staging": "failure"}, "outputs": started},
       {"rollback-staging": True, **none_prod})
expect("E2E succeeded, prod on (positive control)",
       {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true"}, "outputs": started},
       {"deploy-production": True, "verify-production": True, "rollback-production": False})
expect("prod value other than true", {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "1"},
       "outputs": started}, none_prod)
expect("smoke failed", {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true"},
       "outcome": {"smoke-staging": "failure"}, "outputs": started},
       {"e2e-staging": False, "rollback-staging": True, **none_prod})
expect("sign-in settings incomplete: deploy-staging failed before the Railway apply",
       {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true"},
        "outcome": {"deploy-staging": "failure"}, "outputs": {}},
       {"smoke-staging": False, "e2e-staging": False, "rollback-staging": False, **none_prod})
expect("deploy-staging failed during the Railway apply",
       {"ctx": {**push}, "outcome": {"deploy-staging": "failure"}, "outputs": started},
       {"rollback-staging": True, **none_prod})
dispatch = {"github.event_name": "workflow_dispatch", "github.ref": "refs/heads/main", "vars.SAAS_CD_ENABLED": "true",
            "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true"}
expect("manual dispatch, target production", {"ctx": {**dispatch, "inputs.target": "production"}, "outputs": started}, none_prod)
expect("manual dispatch, target staging", {"ctx": {**dispatch, "inputs.target": "staging"}, "outputs": started},
       {"deploy-staging": True, **none_prod})
expect("cd-saas disabled", {"ctx": {**push, "vars.SAAS_CD_ENABLED": "", "vars.STAGING_E2E_ENABLED": "true",
       "vars.PROD_INFRA_ENABLED": "true"}}, {"build": False, "deploy-staging": False, **none_prod})
expect("docs-only push skipped by gate",
       {"ctx": {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true", "gate.changed": "false"}},
       {"build": False, "deploy-staging": False, "smoke-staging": False, "e2e-staging": False, "rollback-staging": False, **none_prod})
all_on = {**push, "vars.STAGING_E2E_ENABLED": "true", "vars.PROD_INFRA_ENABLED": "true"}
expect("run cancelled after a successful E2E", {"ctx": all_on, "outputs": started, "cancel_after": "e2e-staging"},
       {"e2e-staging": True, "rollback-staging": False, **none_prod})
expect("run cancelled after build", {"ctx": all_on, "outputs": started, "cancel_after": "build"},
       {"deploy-staging": False, "smoke-staging": False, "e2e-staging": False, **none_prod})
expect("run cancelled after deploy-staging", {"ctx": all_on, "outputs": started, "cancel_after": "deploy-staging"},
       {"smoke-staging": False, "e2e-staging": False, "rollback-staging": False, **none_prod})
expect("run cancelled after a failed smoke check: rollback still runs",
       {"ctx": all_on, "outcome": {"smoke-staging": "failure"}, "outputs": started, "cancel_after": "smoke-staging"},
       {"rollback-staging": True, **none_prod})
expect("run cancelled after a failed production verification: rollback still runs",
       {"ctx": all_on, "outcome": {"verify-production": "failure"}, "outputs": started, "cancel_after": "verify-production"},
       {"deploy-production": True, "rollback-production": True})
for j in order:
    if "always()" in str(jobs[j].get("if", "")) and not j.startswith("rollback-"):
        failures.append("%s: always() keeps a deploying job running after a cancellation; use !cancelled()" % j)

steps = [s.get("name", "") + "\n" + s.get("run", "") for s in jobs["deploy-staging"]["steps"]]
jobs.setdefault("smoke-staging", {"steps": []})
def index(needle):
    return next((i for i, s in enumerate(steps) if needle in s), -1)
checked, applied = index("assert-auth-config.sh"), index("tofu apply staging")
if not (0 <= checked < applied):
    failures.append("deploy-staging: sign-in settings check, then the full apply, in that order")
for j in ("deploy-staging", "deploy-production"):
    if int(jobs[j].get("timeout-minutes", 0)) < 180:
        failures.append("%s: timeout-minutes below 180 (lock waits, untaint, two 15-minute health checks, plus optional Phase 1 initial bootstrap apply)" % j)
prod_steps = jobs["deploy-production"]["steps"]
prod_text = [s.get("name", "") + "\n" + s.get("run", "") + "\n" + str(s.get("uses", "")) for s in prod_steps]
head_i = next((i for i, t in enumerate(prod_text) if "assert-main-head.sh" in t), -1)
first_work = next((i for i, t in enumerate(prod_text) if "actions/checkout@" not in t and "assert-main-head.sh" not in t), -1)
if not (0 <= head_i < first_work):
    failures.append("deploy-production: assert-main-head.sh must run before anything is built or published")
def guard_before(job, needle, arg, work_needles):
    texts = [s.get("name", "") + "\n" + s.get("run", "") + "\n" + str(s.get("uses", "")) for s in jobs[job]["steps"]]
    gi = next((i for i, t in enumerate(texts) if needle in t), -1)
    wi = [i for i, t in enumerate(texts) if any(w in t for w in work_needles)]
    if gi < 0 or ("%s %s" % (needle, arg)) not in texts[gi] or not wi or gi > min(wi):
        failures.append("%s: %s %s must run before %s" % (job, needle, arg, " / ".join(work_needles)))
    return gi
guard_before("deploy-staging", "assert-auth-config.sh", "staging", ["tofu -chdir=infra/envs/staging apply"])
auth_prod_i = guard_before("deploy-production", "assert-auth-config.sh", "production",
                           ["docker/build-push-action@", "tofu -chdir=infra/envs/prod apply"])
if not (0 <= head_i and auth_prod_i == head_i + 1):
    failures.append("deploy-production: assert-auth-config.sh production must come right after assert-main-head.sh")
# A guard must still count where it stands: no `if:`, no `continue-on-error` (step or job), and a
# `run:` that is exactly the expected call (nothing appended, such as `|| true`).
guard_runs = {
    ("deploy-staging", "assert-auth-config.sh"): "bash infra/scripts/assert-auth-config.sh staging",
    ("deploy-production", "assert-main-head.sh"): 'bash infra/scripts/assert-main-head.sh "$SHA"',
    ("deploy-production", "assert-auth-config.sh"): "bash infra/scripts/assert-auth-config.sh production",
    ("deploy-production", "assert-staging-runs.sh"): "set -euo pipefail\nsource infra/scripts/tofu-env.sh\n"
        "tofu -chdir=infra/envs/staging init -input=false\n"
        'bash infra/scripts/assert-staging-runs.sh "$STAGED_GW" "$STAGED_WEB"',
    ("deploy-staging", "assert-railway-deployments.sh"): "bash infra/scripts/assert-railway-deployments.sh infra/envs/staging",
    ("deploy-production", "assert-railway-deployments.sh"): "bash infra/scripts/assert-railway-deployments.sh infra/envs/prod",
}
guard_names = sorted({g for _, g in guard_runs})
for j, job in jobs.items():
    for s in job.get("steps", []):
        for g in guard_names:
            if g not in s.get("run", ""):
                continue
            label = "%s: step %r (%s)" % (j, s.get("name", ""), g)
            if (j, g) not in guard_runs:
                failures.append(label + ": this guard is not expected in this job")
                continue
            if s.get("run", "").strip() != guard_runs[(j, g)]:
                failures.append(label + ": run must be exactly %r" % guard_runs[(j, g)])
            # `shell:` ("true {0}" turns the script into a no-op), `working-directory:` and any
            # other key could change what the run does: only these keys are allowed.
            for key in s:
                if key not in ("name", "id", "run", "env", "timeout-minutes"):
                    failures.append(label + ": a guard step must not have %s" % key)
            for key in ("BASH_ENV", "ENV"):
                if key in (s.get("env") or {}):
                    failures.append(label + ": a guard step must not set %s (bash would run that file first)" % key)
for j, g in guard_runs:
    if sum(g in s.get("run", "") for s in jobs[j]["steps"]) != 1:
        failures.append("%s: %s must run exactly once" % (j, g))
for j in sorted({j for j, _ in guard_runs}):
    for key in ("continue-on-error", "defaults"):
        if key in jobs[j]:
            failures.append("%s: a job with guards must not have %s" % (j, key))
    for key in ("BASH_ENV", "ENV"):
        if key in (jobs[j].get("env") or {}):
            failures.append("%s: a job with guards must not set %s" % (j, key))
for key in ("defaults",):
    if key in wf:
        failures.append("cd-saas.yml: no workflow-level %s (it would apply to every guard step)" % key)
for key in ("BASH_ENV", "ENV"):
    if key in (wf.get("env") or {}):
        failures.append("cd-saas.yml: no workflow-level %s" % key)
for j in ("rollback-staging", "rollback-production"):
    if "assert-auth-config.sh" in "\n".join(s.get("run", "") for s in jobs[j]["steps"]):
        failures.append("%s: a rollback must not be blocked by assert-auth-config.sh" % j)
staged_i = next((i for i, t in enumerate(prod_text) if "assert-staging-runs.sh" in t), -1)
work_i = [i for i, t in enumerate(prod_text) if "docker/build-push-action@" in t or "tofu -chdir=infra/envs/prod apply" in t]
if not (0 <= staged_i and work_i and staged_i < min(work_i)):
    failures.append("deploy-production: assert-staging-runs.sh must run before the production image is built and before any prod apply")
staged_env = (prod_steps[staged_i].get("env", {}) if staged_i >= 0 else {})
if staged_env.get("STAGED_GW") != "${{ needs.deploy-staging.outputs.gateway_image }}" or \
   staged_env.get("STAGED_WEB") != "${{ needs.deploy-staging.outputs.web_image }}":
    failures.append("deploy-production: assert-staging-runs.sh must compare deploy-staging's gateway_image and web_image outputs")
if jobs["deploy-staging"].get("outputs", {}).get("web_image") != "${{ steps.images.outputs.web_image }}":
    failures.append("deploy-staging: output web_image missing")
if "assert-staging-runs.sh" in "\n".join(s.get("run", "") for s in jobs["rollback-production"]["steps"]):
    failures.append("rollback-production: must not depend on staging (a production rollback restores production's own previous images)")
for j in ("deploy-staging", "rollback-staging", "deploy-production", "rollback-production"):
    for name in ("BETTER_AUTH_SECRET", "BETTER_AUTH_API_KEY", "GOOGLE_CLIENT_SECRET", "RESEND_API_KEY"):
        if jobs[j].get("env", {}).get(name) != "${{ secrets.%s }}" % name:
            failures.append("%s: %s must come from the GitHub environment's secrets" % (j, name))
smoke_env = jobs["smoke-staging"].get("env", {})
budget = int(smoke_env.get("DOMAINS_WAIT_SECONDS", 10**9)) + int(smoke_env.get("SMOKE_TIMEOUT", 10**9))
if budget > (int(jobs["smoke-staging"].get("timeout-minutes", 0)) - 10) * 60:
    failures.append("smoke-staging: domain and smoke waits (%ss) do not fit in the job limit with 10 minutes of margin" % budget)
smoke = "\n".join(s.get("run", "") for s in jobs["smoke-staging"]["steps"])
for needle in ("smoke-deployed.sh", "/api/health", "railway-domain-status.sh", "$GFCT_CLIENT_ID", "DOMAINS_WAIT_SECONDS"):
    if needle not in smoke:
        failures.append("smoke-staging: missing " + needle)
print("\n".join(failures) if failures else "ok")
PY2
  ) || gating_out="evaluator crashed: $gating_out"
  check "cd-saas.yml: production, E2E and rollback gating under 20 scenarios, cancellation included" test "$gating_out" = ok
  if [[ $gating_out != ok ]]; then while IFS= read -r line; do echo "  $line"; done <<<"$gating_out"; fi
fi

# ---------------------------------------------------------------- 15. web CDN
# Railway's CDN sits in front of the web service only. Planned on the staging and prod roots of
# step 12 (no refresh, the Railway provider pointed at the mock): enabled by default with HTML
# never cached and a full purge on deploy, explicitly off when web_cdn_enabled = false (an absent
# block would leave Railway's setting as it was), and always off on the gateway. The routes stay
# out of the cache because web/ answers `no-store` on /api (next.config.ts) and Next.js answers
# `private, no-store` on dynamically rendered pages; this guards the first half.
echo "== 15. web CDN: web service only, switchable per environment"
cdn_plan() { # <dir> <true|false> -> JSON {web, gateway} of the planned cdn blocks
  local dir=$1 enabled=$2
  "$tofu_bin" -chdir="$dir" plan -refresh=false -target=module.railway -var-file=dry.tfvars.json \
    -var "web_cdn_enabled=$enabled" -out="cdn-$enabled.plan" -no-color >>"$work/tofu.log" 2>&1 &&
    "$tofu_bin" -chdir="$dir" show -json "cdn-$enabled.plan" 2>>"$work/tofu.log" |
    jq -c '[.resource_changes[] | select(.type == "railway_service") | {key: .name, value: .change.after.cdn}] | from_entries'
}
prod_railway_project_contract() {
  python3 - "$root/infra/envs/prod/main.tf" "$root/infra/envs/prod/outputs.tf" <<'PY2'
import re, sys
main = open(sys.argv[1], encoding="utf-8").read()
outputs = open(sys.argv[2], encoding="utf-8").read()
start = main.find('resource "railway_project" "saas_prod"')
end = re.search(r'\n(?:resource|data|module|output|removed) ', main[start + 1:], re.M) if start >= 0 else None
project = main[start: start + 1 + end.start() if end else None]
ok = (
    start >= 0
    and 'name                     = "gitfacet-saas-prod"' in project
    and 'default_environment_name = "production"' in project
    and 'prevent_destroy = true' in project
    and re.search(r'output "project_id"\s*\{[^}]*value\s*=\s*railway_project\.saas_prod\.id', outputs, re.S)
    and re.search(r'output "environment_id"\s*\{[^}]*value\s*=\s*railway_project\.saas_prod\.default_environment_id', outputs, re.S)
    and 'terraform_remote_state' not in main
    and 'schema_name = "staging"' not in main
)
sys.exit(0 if ok else 1)
PY2
}
check "prod: dedicated gitfacet-saas-prod project, protected state, outputs, no staging state coupling" \
  prod_railway_project_contract
for env in staging prod; do
  dir=$work/first-deploy-$env
  on=$(cdn_plan "$dir" true || echo '{}')
  check "$env: CDN on for web (HTML never cached, purge all on deploy)" \
    jq -e '.web.enabled == true and .web.html_caching == "never" and .web.purge_on_deploy == "all"' <<<"$on"
  check "$env: CDN explicitly off on the gateway" jq -e '.gateway.enabled == false' <<<"$on"
  off=$(cdn_plan "$dir" false || echo '{}')
  check "$env: web_cdn_enabled = false switches the web CDN off" \
    jq -e '.web.enabled == false and .gateway.enabled == false' <<<"$off"
done
check "web/next.config.ts: Cache-Control no-store on every /api route" \
  grep -Fq '{ source: "/api/(.*)", headers: [{ key: "Cache-Control", value: "no-store" }] }' "$root/web/next.config.ts"

# ---------------------------------------------------------------- 16. service variables vs images
# The gateway's first deployment failed because its service lacked GITFACET_CONTROL_URL. Every
# variable an image requires must be set on its service, and every variable a service sets must be
# read by its image: infra/tests/service-env.py derives both lists from the code (server/, web/)
# and checks the variable_names output planned in step 15 (names only).
echo "== 16. Railway services give their images every variable they require"
storage_variable_declarations() {
  local env=$1 vars="$root/infra/envs/$1/variables.tf"
  python3 - "$vars" <<'PY2'
import re, sys
s = open(sys.argv[1], encoding="utf-8").read()
ok = True
for name in ("github_storage_app_id", "github_storage_app_private_key"):
    m = re.search(r'variable "' + name + r'"\s*\{(.*?)\n\}', s, re.S)
    ok = ok and m is not None and re.search(r'\bsensitive\s*=\s*true\b', m.group(1)) is not None
sys.exit(0 if ok else 1)
PY2
}
for env in staging prod; do
  check "$env: storage App ID and private key variables are sensitive" storage_variable_declarations "$env"
done
for env in staging prod; do
  dir=$work/first-deploy-$env
  show_variable_names() {
    "$tofu_bin" -chdir="$dir" show -json cdn-true.plan >"$dir/show.json" 2>>"$work/tofu.log" &&
      jq '.planned_values.outputs.variable_names.value' "$dir/show.json" >"$dir/variable-names.json"
  }
  check "$env: extract planned variable names" show_variable_names
  check "$env: planned variable names match what the images require and read" \
    python3 "$root/infra/tests/service-env.py" "$dir/variable-names.json" "$root"
  check "$env: no CI names on web without an App" jq -e \
    '.web | all(startswith("GITHUB_CI_") or startswith("FLY_") or startswith("CI_JOB_") | not)' "$dir/variable-names.json"
  check "$env: web variables remain visible without an App" jq -e \
    '.resource_changes[] | select(.type == "railway_service" and .name == "web") |
     .change.after_sensitive.variables != true' "$dir/show.json"
  ci_plan() {
    TF_VAR_github_ci_app='{"id":"ci-canary-id","slug":"runner-app","private_key":"ci-canary-key","client_id":"ci-canary-client","client_secret":"ci-canary-secret"}' \
      TF_VAR_github_ci_oidc_audience=runner-audience \
      "$tofu_bin" -chdir="$dir" plan -refresh=false -input=false -target=module.railway \
        -var-file=dry.tfvars.json -out=ci.plan -no-color >"$dir/ci-plan.out" 2>&1 &&
      "$tofu_bin" -chdir="$dir" show -json ci.plan >"$dir/ci-show.json" 2>>"$work/tofu.log" &&
      jq '.planned_values.outputs.variable_names.value' "$dir/ci-show.json" >"$dir/variable-names-ci.json"
  }
  check "$env: plan with a complete GitHub CI App" ci_plan
  check "$env: only the seven CI names are added to web" jq -es '
    .[1] == (.[0] | .web |= (. + ["GITHUB_CI_MODE", "GITHUB_CI_APP_SLUG", "GITHUB_CI_OIDC_AUDIENCE",
      "GITHUB_CI_APP_ID", "GITHUB_CI_APP_PRIVATE_KEY", "GITHUB_CI_APP_CLIENT_ID", "GITHUB_CI_APP_CLIENT_SECRET"] | sort))' \
    "$dir/variable-names.json" "$dir/variable-names-ci.json"
  check "$env: only CI mode, slug and audience are added as plain variables" jq -es '
    def web: .resource_changes[] | select(.type == "railway_service" and .name == "web") | .change;
    (.[1] | web | .after_sensitive.variables) == (.[0] | web | .after_sensitive.variables) and
    (.[1] | web | .after.variables) == ((.[0] | web | .after.variables) +
      {GITHUB_CI_MODE:"github", GITHUB_CI_APP_SLUG:"runner-app", GITHUB_CI_OIDC_AUDIENCE:"runner-audience"})' \
    "$dir/show.json" "$dir/ci-show.json"
  check "$env: GitHub CI variable names pass service-env.py" \
    python3 "$root/infra/tests/service-env.py" "$dir/variable-names-ci.json" "$root"
  check "$env: GitHub CI secret canaries are absent from plan text" plan_text_omits "$dir" ci.plan ci-canary-
  for ci_trigger in GITHUB_CI_MODE GITHUB_CI_APP_ID GITHUB_CI_APP_PRIVATE_KEY; do
    jq --arg name "$ci_trigger" '.web |= (. + [$name])' "$dir/variable-names.json" >"$dir/variable-names-ci-$ci_trigger.json"
    ci_rc=0
    python3 "$root/infra/tests/service-env.py" "$dir/variable-names-ci-$ci_trigger.json" "$root" >/dev/null 2>"$dir/service-env-$ci_trigger.err" || ci_rc=$?
    check "$env: partial GitHub CI App setting $ci_trigger is refused (rc=$ci_rc)" \
      test "$ci_rc" = 1
  done
  fly_plan() {
    TF_VAR_ci_job_oidc_private_key=fly-canary-key TF_VAR_fly_api_token=${1-fly-canary-token} TF_VAR_fly_ci_org=ci-org \
      TF_VAR_fly_ci_runner_image=ghcr.io/gitfacet/ci-runner:v2 \
      "$tofu_bin" -chdir="$dir" plan -refresh=false -input=false -target=module.railway \
        -var-file=dry.tfvars.json -out=fly.plan -no-color >"$dir/fly-plan.out" 2>&1 &&
      "$tofu_bin" -chdir="$dir" show -json fly.plan >"$dir/fly-show.json" 2>>"$work/tofu.log" &&
      jq '.planned_values.outputs.variable_names.value' "$dir/fly-show.json" >"$dir/variable-names-fly.json"
  }
  added_to_web() {
    jq -es --argjson names "$1" '.[1] == (.[0] | .web |= (. + $names | sort))' "$dir/variable-names.json" "$dir/variable-names-fly.json"
  }
  check "$env: plan with a job identity key and no Fly token" fly_plan ""
  check "$env: only the job identity key is added to web" added_to_web '["CI_JOB_OIDC_PRIVATE_KEY"]'
  check "$env: plan with managed Fly CI" fly_plan
  check "$env: only the managed CI names are added to web" added_to_web \
    '["CI_JOB_OIDC_PRIVATE_KEY", "FLY_API_TOKEN", "FLY_CI_MODE", "FLY_CI_ORG", "FLY_CI_RUNNER_IMAGE"]'
  check "$env: managed CI variable names pass service-env.py" \
    python3 "$root/infra/tests/service-env.py" "$dir/variable-names-fly.json" "$root"
  check "$env: managed CI secret canaries are absent from plan text" plan_text_omits "$dir" fly.plan fly-canary-
  # Exercise the non-empty Grafana configuration as well as the default-empty path. The header
  # is sensitive in OpenTofu, so the plan must succeed while redacting its base64 token.
  otel_plan="$dir/otel.plan"
  otel_output="$dir/otel-plan.out"
  otel_token='dGVzdDp0b2tlbg=='
  otel_rc=0
  TF_VAR_otel_exporter_otlp_endpoint='https://otlp-gateway-prod-eu-west-2.grafana.net/otlp' \
    TF_VAR_otel_exporter_otlp_headers="Authorization=Basic%20$otel_token" \
    "$tofu_bin" -chdir="$dir" plan -refresh=false -input=false -target=module.railway \
      -var-file=dry.tfvars.json -out="$otel_plan" -no-color >"$otel_output" 2>&1 || otel_rc=$?
  check "$env: Grafana OTLP variables plan successfully with sensitive headers (rc=$otel_rc)" \
    test "$otel_rc" = 0
  show_otel_variable_names() {
    "$tofu_bin" -chdir="$dir" show -json "$otel_plan" >"$dir/otel-show.json" 2>>"$work/tofu.log" &&
      jq '.planned_values.outputs.variable_names.value' "$dir/otel-show.json" >"$dir/variable-names-otel.json"
  }
  check "$env: extract Grafana planned variable names" show_otel_variable_names
  check "$env: Grafana OTLP endpoint and headers appear in gateway variable names" jq -e \
    '.gateway | index("OTEL_EXPORTER_OTLP_ENDPOINT") and index("OTEL_EXPORTER_OTLP_HEADERS")' \
    "$dir/variable-names-otel.json"
  check "$env: Grafana OTLP variable names pass service-env.py" \
    python3 "$root/infra/tests/service-env.py" "$dir/variable-names-otel.json" "$root"
  # shellcheck disable=SC2016 # expanded inside bash -c
  check "$env: Grafana OTLP header token is absent from plan output" \
    bash -c '! grep -Fq "$1" "$2"' _ "$otel_token" "$otel_output"
  storage_plan="$dir/storage.plan"
  storage_output="$dir/storage-plan.out"
  storage_rc=0
  "$tofu_bin" -chdir="$dir" plan -refresh=false -input=false -target=module.railway \
    -var-file=dry.tfvars.json -out="$storage_plan" -no-color >"$storage_output" 2>&1 || storage_rc=$?
  check "$env: all nine GitHub Storage variables plan successfully (rc=$storage_rc)" test "$storage_rc" = 0
  show_storage_variable_names() {
    "$tofu_bin" -chdir="$dir" show -json "$storage_plan" >"$dir/storage-show.json" 2>>"$work/tofu.log" &&
      jq '.planned_values.outputs.variable_names.value' "$dir/storage-show.json" >"$dir/variable-names-storage.json"
  }
  check "$env: extract GitHub Storage planned variable names" show_storage_variable_names
  check "$env: all nine GITHUB_STORAGE names appear on web" jq -e \
    '.web | (index("GITHUB_STORAGE_MODE") and index("GITHUB_STORAGE_APP_ID") and index("GITHUB_STORAGE_APP_PRIVATE_KEY") and index("GITHUB_STORAGE_ORG") and index("GITHUB_STORAGE_INSTALLATION_ID") and index("GITHUB_STORAGE_POOL") and index("GITHUB_STORAGE_MUTATION_CONCURRENCY") and index("GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS") and index("GITHUB_STORAGE_MAX_RETRIES"))' \
    "$dir/variable-names-storage.json"
  check "$env: GitHub Storage variable names pass service-env.py" \
    python3 "$root/infra/tests/service-env.py" "$dir/variable-names-storage.json" "$root"
  check "$env: GitHub Storage App ID canary is absent from plan output" \
    plan_text_omits "$dir" "$storage_plan" storage-canary-app-id
  check "$env: GitHub Storage private key canary is absent from plan output" \
    plan_text_omits "$dir" "$storage_plan" storage-canary-pem-key
  # Negative control: the variable set of the failed first deployment.
  jq '.gateway |= (map(select(. != "GITFACET_CONTROL_URL")) + ["INTERNAL_API_URL"])' "$dir/variable-names.json" >"$dir/variable-names-old.json"
  python3 "$root/infra/tests/service-env.py" "$dir/variable-names-old.json" "$root" >/dev/null 2>"$dir/service-env.err" && rc=0 || rc=$?
  # shellcheck disable=SC2016 # expanded by eval
  check "$env: the failed first deployment's gateway variables are refused, missing and unread names named (rc=$rc)" \
    eval '[[ $rc == 1 ]] && grep -Fq "requires GITFACET_CONTROL_URL" "$dir/service-env.err" && grep -Fq "sets INTERNAL_API_URL, which nothing" "$dir/service-env.err"'
done

# ---------------------------------------------------------------- 17. failed Railway deployment
# cd-saas.yml, after a failed apply: railway-deploy-logs.sh prints the last 100 build and deploy log
# lines of each service whose latest deployment did not succeed (mock Railway: 150 lines each),
# asks Railway for nothing but deployments and logs, and never fails the job. Before the apply,
# untaint-railway-services.sh clears the taint a failed FIRST deployment leaves (lachieh/railway
# saves the service, then fails; the replacement plan would fail with "already exists").
echo "== 17. failed Railway deployment: logs printed, tainted service untainted"
cat >"$fake_bin/tofu" <<'FAKETOFU'
#!/usr/bin/env bash
# Fake tofu: `show -json` answers FAKE_TOFU_STATE, `untaint` is logged to FAKE_TOFU_LOG.
case "$*" in
  *"show -json"*) cat "${FAKE_TOFU_STATE:?}" ;;
  *" untaint "*) echo "$*" >>"${FAKE_TOFU_LOG:?}"; echo "Resource instance ${*: -1} has been successfully untainted." ;;
  *) echo "fake tofu: unexpected call: $*" >&2; exit 1 ;;
esac
FAKETOFU
chmod +x "$fake_bin/tofu"
jq -n '{format_version: "1.0", values: {root_module: {child_modules: [{address: "module.railway", resources: [
  {address: "module.railway.railway_service.web", mode: "managed", type: "railway_service", name: "web",
   values: {name: "web", railway_id: "svc-web-ok", environment_id: "env-dry"}},
  {address: "module.railway.railway_service.gateway", mode: "managed", type: "railway_service", name: "gateway", tainted: true,
   values: {name: "gateway", railway_id: "svc-failed-gateway", environment_id: "env-dry", variables: {PORT: "8080"}}},
  {address: "module.railway.railway_volume.gateway_cache", mode: "managed", type: "railway_volume", name: "gateway_cache", tainted: true,
   values: {name: "git-acl-cache"}}]}]}}}' >"$work/fake-state.json"
n=$(ncalls)
TOFU=$fake_bin/tofu FAKE_TOFU_STATE=$work/fake-state.json bash "$root/infra/scripts/railway-deploy-logs.sh" infra/envs/staging \
  >"$work/logs.out" 2>"$work/logs.err" && rc=0 || rc=$?
check "railway-deploy-logs.sh: exit 0 (rc=$rc)" test "$rc" = 0
# shellcheck disable=SC2016 # expanded by eval
check "railway-deploy-logs.sh: gateway build and deploy logs, 100 lines each, the last one included" \
  eval '[[ $(grep -c "^== gateway: " "$work/logs.out") == 2 ]] && [[ $(grep -c " info build line " "$work/logs.out") == 99 ]] && [[ $(grep -c " info deploy line " "$work/logs.out") == 99 ]] && [[ $(grep -c "GITFACET_CONTROL_URL is required second line" "$work/logs.out") == 2 ]] && ! grep -q "line 50 of" "$work/logs.out"'
# shellcheck disable=SC2016 # expanded by eval
check "railway-deploy-logs.sh: no logs for a service whose deployment succeeded" \
  eval '! grep -q "^== web" "$work/logs.out" && [[ $(since "$n" | jq -s "[.[] | select(.service == \"railway\" and .operation == \"Deployments\")] | length") == 2 ]]'
check "railway-deploy-logs.sh: only deployments and logs requested (no variables)" \
  test "$(since "$n" | jq -s '[.[] | select(.service == "railway") | .operation] | unique == ["BuildLogs", "DeploymentLogs", "Deployments"]')" = true
RAILWAY_GQL_RETRY_DELAY=0 RAILWAY_GRAPHQL_ENDPOINT=http://127.0.0.1:9/graphql/v2 \
  TOFU=$fake_bin/tofu FAKE_TOFU_STATE=$work/fake-state.json \
  bash "$root/infra/scripts/railway-deploy-logs.sh" infra/envs/staging >/dev/null 2>&1 && rc=0 || rc=$?
check "railway-deploy-logs.sh: Railway unreachable still exits 0 (rc=$rc)" test "$rc" = 0
TOFU=$fake_bin/tofu FAKE_TOFU_STATE=/nonexistent bash "$root/infra/scripts/railway-deploy-logs.sh" infra/envs/staging >/dev/null 2>&1 && rc=0 || rc=$?
check "railway-deploy-logs.sh: unreadable state still exits 0 (rc=$rc)" test "$rc" = 0
: >"$work/untaint.log"
TOFU=$fake_bin/tofu FAKE_TOFU_STATE=$work/fake-state.json FAKE_TOFU_LOG=$work/untaint.log \
  bash "$root/infra/scripts/untaint-railway-services.sh" infra/envs/staging >/dev/null && rc=0 || rc=$?
# shellcheck disable=SC2016 # expanded by eval
check "untaint-railway-services.sh: only the tainted Railway service is untainted (rc=$rc)" \
  eval '[[ $rc == 0 ]] && [[ $(cat "$work/untaint.log") == "-chdir=infra/envs/staging untaint -lock-timeout=10m module.railway.railway_service.gateway" ]]'
jq 'del(.. | .tainted?)' "$work/fake-state.json" >"$work/fake-state-clean.json"
: >"$work/untaint.log"
TOFU=$fake_bin/tofu FAKE_TOFU_STATE=$work/fake-state-clean.json FAKE_TOFU_LOG=$work/untaint.log \
  bash "$root/infra/scripts/untaint-railway-services.sh" infra/envs/staging >/dev/null && rc=0 || rc=$?
# shellcheck disable=SC2016 # expanded by eval
check "untaint-railway-services.sh: nothing tainted, nothing done (rc=$rc)" eval '[[ $rc == 0 && ! -s $work/untaint.log ]]'
cdsaas_failure_steps() {
  python3 - "$root/.github/workflows/cd-saas.yml" <<'PY2'
import json, subprocess, sys
try:  # same fallback as step 14
    import yaml
    wf = yaml.safe_load(open(sys.argv[1], encoding="utf-8"))
except ImportError:
    wf = json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", sys.argv[1]], text=True))
jobs = wf["jobs"]
ok = True
for job, env in (("deploy-staging", "staging"), ("deploy-production", "prod")):
    steps = jobs[job]["steps"]
    runs = [s.get("run", "") for s in steps]
    apply = next(i for i, r in enumerate(runs) if f"tofu -chdir=infra/envs/{env} apply -auto-approve" in r and "-target" not in r)
    untaint = next((i for i, r in enumerate(runs) if f"untaint-railway-services.sh infra/envs/{env}" in r), None)
    logs = next((i for i, r in enumerate(runs) if f"railway-deploy-logs.sh infra/envs/{env}" in r), None)
    health = next((i for i, r in enumerate(runs) if f"assert-railway-deployments.sh infra/envs/{env}" in r), None)
    ok = ok and untaint is not None and untaint < apply
    ok = ok and health == apply + 1 and logs == apply + 2 and str(steps[logs].get("if", "")).startswith("failure()") and steps[logs].get("continue-on-error") is True
sys.exit(0 if ok else 1)
PY2
}
check "cd-saas.yml: untaint before each Railway apply, deployment check right after it, then logs on failure, never failing the job" cdsaas_failure_steps

# Deploy logs of a deployment that may have served traffic hold customer data: in production, only
# a FAILED deployment (never healthy, so no traffic) has its deploy logs printed; build logs always.
railway_state() { # railway_state <file> <gateway service id> <web service id>
  jq -n --arg g "$2" --arg w "$3" '{values: {root_module: {child_modules: [{resources: [
    {address: "module.railway.railway_service.gateway", mode: "managed", type: "railway_service", values: {name: "gateway", railway_id: $g, environment_id: "env-dry"}},
    {address: "module.railway.railway_service.web", mode: "managed", type: "railway_service", values: {name: "web", railway_id: $w, environment_id: "env-dry"}}]}]}}}' >"$1"
}
railway_state "$work/state-crashed.json" svc-status-CRASHED-gateway svc-status-SUCCESS-web
for env in prod staging; do
  TOFU=$fake_bin/tofu FAKE_TOFU_STATE=$work/state-crashed.json bash "$root/infra/scripts/railway-deploy-logs.sh" "infra/envs/$env" \
    >"$work/logs-$env.out" 2>"$work/logs-$env.err" && rc=0 || rc=$?
done
# shellcheck disable=SC2016 # expanded by eval
check "railway-deploy-logs.sh: CRASHED in production prints build logs and a pointer, no deploy log line" \
  eval '[[ $(grep -c " info build line " "$work/logs-prod.out") == 99 ]] && ! grep -q "deploy line\|deploy logs of" "$work/logs-prod.out" && grep -q "deployment dep-svc-status-CRASHED-gateway is CRASHED: .*not printed in production" "$work/logs-prod.err"'
# shellcheck disable=SC2016 # expanded by eval
check "railway-deploy-logs.sh: CRASHED in staging prints build and deploy logs" \
  eval '[[ $(grep -c " info build line " "$work/logs-staging.out") == 99 && $(grep -c " info deploy line " "$work/logs-staging.out") == 99 ]] && [[ ! -s $work/logs-staging.err ]]'
railway_state "$work/state-failed.json" svc-failed-gateway svc-status-SUCCESS-web
TOFU=$fake_bin/tofu FAKE_TOFU_STATE=$work/state-failed.json bash "$root/infra/scripts/railway-deploy-logs.sh" infra/envs/prod \
  >"$work/logs-prodf.out" 2>/dev/null && rc=0 || rc=$?
# shellcheck disable=SC2016 # expanded by eval
check "railway-deploy-logs.sh: FAILED in production (never served) prints build and deploy logs" \
  eval '[[ $rc == 0 && $(grep -c " info build line " "$work/logs-prodf.out") == 99 && $(grep -c " info deploy line " "$work/logs-prodf.out") == 99 ]]'

# ---------------------------------------------------------------- 17b. Railway bootstrap recovery and rollback guards
echo "== 17b. Railway bootstrap recovery, orphan cleanup, and rollback guards"
cat >"$fake_bin/prepare-tofu" <<'FAKETOFU'
#!/usr/bin/env bash
case "$*" in
  *" state list"*)
    if [[ -n ${FAKE_STATE_ERR:-} ]]; then printf '%s\n' "$FAKE_STATE_ERR" >&2; exit 1; fi
    printf '%s\n' "${FAKE_STATE_LIST:-}" ;;
  *" show -json"*) cat "${FAKE_SHOW_JSON:?}" ;;
  *" output -raw project_id"*) printf '%s\n' "${FAKE_PROJECT_ID:-}" ;;
  *" apply "*) printf '%s\n' "$*" >>"${FAKE_APPLY_LOG:?}" ;;
  *) echo "unexpected fake tofu call: $*" >&2; exit 2 ;;
esac
FAKETOFU
chmod +x "$fake_bin/prepare-tofu"
prepare_fixture() {
  # <state list> <project id or empty> <fixture JSON>
  unset FAKE_STATE_ERR
  export FAKE_STATE_LIST=$1 FAKE_PROJECT_ID=${2:-} FAKE_APPLY_LOG=$work/prepare-applies
  : >"$FAKE_APPLY_LOG"
  jq -n --arg id "${2:-}" '{values:{root_module:{resources:(if $id == "" then [] else [{type:"railway_project",values:{id:$id}}] end)}}}' >"$work/prepare-show.json"
  export FAKE_SHOW_JSON=$work/prepare-show.json
  printf '%s\n' "$3" >"$work/mock/railway_orphans.json"
}
orphan_fixture() {
  jq -n '{id:"p-bootstrap", services:{edges:[{node:{id:"s-web",name:"web"}},{node:{id:"s-gateway",name:"gateway"}},{node:{id:"s-postgres",name:"postgres"}}]}, volumes:{edges:[{node:{id:"v-gateway_cache",name:"git-acl-cache"}},{node:{id:"v-gateway_cache-att",name:"git-acl-cache"}},{node:{id:"v-post",name:"postgres-volume"}},{node:{id:"v-att",name:"attached"}}]}, environments:{edges:[{node:{id:"e-prod",serviceInstances:{edges:[{node:{serviceId:"s-postgres"}}]},volumeInstances:{edges:[{node:{volumeId:"v-gateway_cache-att",serviceId:"s-postgres"}},{node:{volumeId:"v-att",serviceId:"s-postgres"}}]}}}]}}'
}
fixture=$(orphan_fixture)
n=$(ncalls)
prepare_fixture $'module.railway.railway_volume.gateway_cache\nmodule.railway.railway_service.web\nmodule.railway.railway_service.gateway' p-bootstrap "$fixture"
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web
check "bootstrap steady state fast-path: no GraphQL and no Phase 1 apply" test "$(ncalls)" = "$n" -a ! -s "$FAKE_APPLY_LOG"
n=$(ncalls)
prepare_fixture $'module.railway.railway_service.web\nmodule.railway.railway_service.gateway' p-bootstrap "$fixture"
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web
check "staging recovery: only unattached git-acl-cache deleted, attached git-acl-cache kept, no Phase 1" \
  test "$(jq -r '[.volumes.edges[].node.id] | join(",")' "$work/mock/railway_orphans.json")" = "v-gateway_cache-att,v-post,v-att" -a ! -s "$FAKE_APPLY_LOG"
n=$(ncalls)
prod_fixture=$(jq 'del(.services.edges[] | select(.node.name == "gateway"))' <<<"$fixture")
prepare_fixture module.railway.railway_volume.gateway_cache p-bootstrap "$prod_fixture"
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/prod gw web
prod_bootstrap_kept_gateway_cache_and_disabled_cdn() {
  [[ $(jq -r '[.services.edges[].node.name] | join(",")' "$work/mock/railway_orphans.json") == "postgres" ]] &&
    jq -e '[.volumes.edges[].node.name] | index("git-acl-cache") != null' "$work/mock/railway_orphans.json" >/dev/null &&
    [[ $(grep -c -- '-var web_cdn_enabled=false' "$FAKE_APPLY_LOG") == 1 ]]
}
check "prod bootstrap: web stub deleted, git-acl-cache kept, Phase 1 disables CDN" \
  prod_bootstrap_kept_gateway_cache_and_disabled_cdn
n=$(ncalls)
prepare_fixture '' '' "$fixture"
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web
check "fresh state: no project cleanup, Phase 1 still runs with CDN disabled" \
  test "$(ncalls)" = "$n" -a "$(grep -c -- '-var web_cdn_enabled=false' "$FAKE_APPLY_LOG")" = 1
n=$(ncalls)
prepare_fixture '' '' "$fixture"
FAKE_STATE_ERR='No state file was found!' TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 \
  bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web
check "missing state file error treated as empty state: no GraphQL, Phase 1 disables CDN" \
  test "$(ncalls)" = "$n" -a "$(grep -c -- '-var web_cdn_enabled=false' "$FAKE_APPLY_LOG")" = 1
n=$(ncalls)
prepare_fixture '' '' "$fixture"
rc=0
FAKE_STATE_ERR='backend unavailable' TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 \
  bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web >/dev/null 2>"$work/prepare-err.out" || rc=$?
unset FAKE_STATE_ERR
state_list_err_failed_closed() {
  [[ $rc != 0 && $(ncalls) == "$n" && ! -s $FAKE_APPLY_LOG ]] &&
    grep -Fq "backend unavailable" "$work/prepare-err.out"
}
check "state list backend error fails closed: non-zero exit, no GraphQL, no Phase 1 apply" \
  state_list_err_failed_closed
bad_fixture=$(jq 'del(.environments.edges[0].node.volumeInstances)' <<<"$fixture")
prepare_fixture 'railway_project.saas' p-bootstrap "$bad_fixture"
rc=0
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 \
  bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web >/dev/null 2>"$work/prepare-bad-api.out" || rc=$?
bad_api_answer_failed_closed() {
  [[ $rc != 0 ]] &&
    grep -Fq "unexpected Railway ProjectOrphans response shape" "$work/prepare-bad-api.out" &&
    jq -e '[.volumes.edges[].node.id] | index("v-gateway_cache") != null' "$work/mock/railway_orphans.json" >/dev/null &&
    jq -e '[.services.edges[].node.id] | index("s-web") != null' "$work/mock/railway_orphans.json" >/dev/null &&
    [[ ! -s $FAKE_APPLY_LOG ]]
}
check "unexpected ProjectOrphans shape fails closed: zero deletions, no Phase 1 apply" \
  bad_api_answer_failed_closed
scoped_fixture=$(jq '.volumes.edges += [{node:{id:"v-gateway_cache-stg",name:"git-acl-cache-staging"}}]' <<<"$fixture")
prepare_fixture $'module.railway.railway_service.web\nmodule.railway.railway_service.gateway' p-bootstrap "$scoped_fixture"
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 \
  bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web git-acl-cache-staging
check "scoped volume arg: only unattached git-acl-cache-staging deleted, git-acl-cache preserved" \
  test "$(jq -r '[.volumes.edges[].node.id] | join(",")' "$work/mock/railway_orphans.json")" = "v-gateway_cache,v-gateway_cache-att,v-post,v-att" -a ! -s "$FAKE_APPLY_LOG"
n=$(ncalls)
prepare_fixture 'railway_project.saas' p-bootstrap "$fixture"
rc=0
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 \
  bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web postgres-volume >/dev/null 2>"$work/prepare-bad-vol.out" || rc=$?
bad_volume_arg_rejected() {
  [[ $rc == 2 && $(ncalls) == "$n" && ! -s $FAKE_APPLY_LOG ]] &&
    grep -Fq "invalid gateway_cache volume name: postgres-volume" "$work/prepare-bad-vol.out"
}
check "postgres-volume argument refused immediately before state or API calls" \
  bad_volume_arg_rejected
reject_fixture=$(jq '.rejectDelete = true' <<<"$fixture")
prepare_fixture $'module.railway.railway_service.web\nmodule.railway.railway_service.gateway' p-bootstrap "$reject_fixture"
rc=0
TOFU=$fake_bin/prepare-tofu RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS=0 \
  bash "$root/infra/scripts/railway-prepare-apply.sh" infra/envs/staging gw web git-acl-cache >/dev/null 2>"$work/prepare-reject-del.out" || rc=$?
reject_delete_failed_closed() {
  [[ $rc != 0 && ! -s $FAKE_APPLY_LOG ]] &&
    grep -Fq "volumeDelete failed" "$work/prepare-reject-del.out"
}
check "volumeDelete=false fails closed before Phase 1 apply" \
  reject_delete_failed_closed
prepare_volume_arg_matches_tofu() {
  python3 - "$root" <<'PY2'
import json, pathlib, re, shlex, subprocess, sys
root = pathlib.Path(sys.argv[1])
wf_path = root / ".github/workflows/cd-saas.yml"
try:
    import yaml
    wf = yaml.safe_load(wf_path.read_text(encoding="utf-8"))
except ImportError:
    wf = json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", str(wf_path)], text=True))

def hcl_block(text, pattern):
    m = re.search(pattern, text)
    assert m, f"block not found: {pattern}"
    depth, in_str, esc = 0, False, False
    for idx in range(m.end() - 1, len(text)):
        ch = text[idx]
        if in_str:
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[m.start():idx + 1]
    raise AssertionError(f"unclosed block: {pattern}")

vars_tf = (root / "infra/modules/railway/variables.tf").read_text(encoding="utf-8")
var_block = hcl_block(vars_tf, r'variable\s+"gateway_cache_volume_name"\s*\{')
m_def = re.search(r'^\s*default\s*=\s*"([^"]+)"', var_block, re.M)
assert m_def, "gateway_cache_volume_name default not found"
default_name = m_def.group(1)

for job_name, env_dir in (("deploy-staging", "infra/envs/staging"), ("deploy-production", "infra/envs/prod")):
    env_tf = (root / env_dir / "main.tf").read_text(encoding="utf-8")
    mod_block = hcl_block(env_tf, r'module\s+"railway"\s*\{')
    m_env = re.search(r'^\s*gateway_cache_volume_name\s*=\s*"([^"]+)"', mod_block, re.M)
    expected = m_env.group(1) if m_env else default_name
    steps = wf["jobs"][job_name]["steps"]
    prep_lines = [
        line for s in steps for line in s.get("run", "").splitlines()
        if "infra/scripts/railway-prepare-apply.sh" in line
    ]
    assert len(prep_lines) == 1, (job_name, prep_lines)
    tokens = shlex.split(prep_lines[0])
    idx = tokens.index("infra/scripts/railway-prepare-apply.sh")
    assert len(tokens) > idx + 4, (job_name, tokens)
    actual = tokens[idx + 4]
    assert actual == expected and actual, (job_name, actual, expected)
PY2
}
check "cd-saas.yml: railway-prepare-apply.sh volume argument matches OpenTofu gateway_cache_volume_name" \
  prepare_volume_arg_matches_tofu
rollback_state_guard_behavior() {
  local prev_bin=$work/prev-bin prev_out=$work/prev.out
  mkdir -p "$prev_bin"
  cat >"$prev_bin/tofu" <<'PREVTOFU'
#!/usr/bin/env bash
case "$*" in
  *" init "*) exit 0 ;;
  *" state list"*) printf '%s\n' "${FAKE_STATE_LIST:-}" ;;
  *" output -json deployed_images"*) echo '{"gateway":"ghcr.io/old-gw","web":"ghcr.io/old-web"}' ;;
  *) echo "unexpected prev tofu call: $*" >&2; exit 2 ;;
esac
PREVTOFU
  chmod +x "$prev_bin/tofu"
  python3 - "$root/.github/workflows/cd-saas.yml" "$root" "$prev_bin" "$prev_out" <<'PY2'
import json, os, subprocess, sys
wf_path, cwd, prev_bin, prev_out = sys.argv[1:5]
try:
    import yaml
    wf = yaml.safe_load(open(wf_path, encoding="utf-8"))
except ImportError:
    wf = json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", wf_path], text=True))
cases = [
    ("module.railway.railway_service.web\nmodule.railway.railway_service.gateway", "ghcr.io/old-gw", "ghcr.io/old-web"),
    ("module.railway.railway_service.web", "", ""),
    ("module.railway.railway_service.gateway", "", ""),
    ("", "", ""),
]
for job_name in ("deploy-staging", "deploy-production"):
    steps = wf["jobs"][job_name]["steps"]
    prev_step = next(s for s in steps if s.get("id") == "previous")
    run_script = prev_step["run"]
    for state_list, exp_gw, exp_web in cases:
        open(prev_out, "w", encoding="utf-8").close()
        env = dict(os.environ)
        env["PATH"] = prev_bin + ":" + env.get("PATH", "")
        env["FAKE_STATE_LIST"] = state_list
        env["GITHUB_OUTPUT"] = prev_out
        subprocess.run(["bash", "-e", "-c", run_script], cwd=cwd, env=env, check=True)
        kv = {}
        for line in open(prev_out, encoding="utf-8"):
            if "=" in line:
                k, v = line.rstrip("\n").split("=", 1)
                kv[k] = v
        assert kv.get("gateway") == exp_gw and kv.get("web") == exp_web, (job_name, state_list, kv)
PY2
}
check "rollback guard: previous step requires both web and gateway state resources" \
  rollback_state_guard_behavior
prepare_fixture '' p-bootstrap "$fixture"
TOFU=$fake_bin/prepare-tofu FAKE_PROJECT_ID='' \
  bash "$root/infra/scripts/railway-deploy-logs.sh" infra/envs/prod >"$work/orphan-logs.out" 2>&1
orphan_logs_showed_stubs() {
  grep -Fq "service web (s-web): zero service instances" "$work/orphan-logs.out" &&
    grep -Fq "volume git-acl-cache (v-gateway_cache): unattached" "$work/orphan-logs.out" &&
    ! grep -Fq "v-gateway_cache-att" "$work/orphan-logs.out"
}
check "empty-state deploy logs: orphan diagnostic fallback uses show -json" \
  orphan_logs_showed_stubs

# assert-railway-deployments.sh, right after a successful apply: fails only on FAILED, CRASHED or
# REMOVED, warns on any other status, fails closed when Railway cannot be read.
health() { # health <state file> [endpoint] -> output in $work/health.out, rc in $rc
  RAILWAY_HEALTH_ATTEMPTS=2 RAILWAY_HEALTH_DELAY=0 \
    RAILWAY_GQL_RETRY_DELAY=$([[ ${2:-} == http://127.0.0.1:9/graphql/v2 ]] && echo 0 || echo 2) \
    RAILWAY_GRAPHQL_ENDPOINT=${2:-$RAILWAY_GRAPHQL_ENDPOINT} \
    TOFU=$fake_bin/tofu FAKE_TOFU_STATE=$1 bash "$root/infra/scripts/assert-railway-deployments.sh" infra/envs/staging \
    >"$work/health.out" 2>&1 && rc=0 || rc=$?
}
railway_state "$work/h.json" svc-status-SUCCESS-gateway svc-status-SLEEPING-web
n=$(ncalls)
health "$work/h.json"
# shellcheck disable=SC2016 # expanded by eval
check "assert-railway-deployments.sh: all healthy passes, deployments only requested" \
  eval '[[ $rc == 0 ]] && ! grep -q "error\|warning" "$work/health.out" && [[ $(since "$n" | jq -sc "[.[] | select(.service == \"railway\") | .operation] | unique") == "[\"Deployments\"]" ]]'
railway_state "$work/h.json" svc-failed-gateway svc-status-SUCCESS-web
health "$work/h.json"
# shellcheck disable=SC2016 # expanded by eval
check "assert-railway-deployments.sh: gateway FAILED fails (rc=$rc)" eval '[[ $rc == 1 ]] && grep -q "error: gateway: latest deployment dep-svc-failed-gateway is FAILED" "$work/health.out"'
for bad in CRASHED REMOVED; do
  railway_state "$work/h.json" "svc-status-$bad-gateway" svc-status-SUCCESS-web
  health "$work/h.json"
  check "assert-railway-deployments.sh: gateway $bad fails (rc=$rc)" test "$rc" = 1
done
railway_state "$work/h.json" svc-status-SUCCESS-gateway svc-status-SOMETHINGNEW-web
health "$work/h.json"
# shellcheck disable=SC2016 # expanded by eval
check "assert-railway-deployments.sh: unknown status warns and passes (rc=$rc)" eval '[[ $rc == 0 ]] && grep -q "warning: web: latest deployment dep-svc-status-SOMETHINGNEW-web is SOMETHINGNEW" "$work/health.out"'
railway_state "$work/h.json" svc-status-SUCCESS-gateway svc-status-SUCCESS-web
health "$work/h.json" http://127.0.0.1:9/graphql/v2
# shellcheck disable=SC2016 # expanded by eval
check "assert-railway-deployments.sh: Railway unreachable fails closed (rc=$rc)" eval '[[ $rc == 1 ]] && [[ $(grep -c "cannot read its latest deployment from Railway after 2 attempts" "$work/health.out") == 2 ]]'
health /nonexistent
# shellcheck disable=SC2016 # expanded by eval
check "assert-railway-deployments.sh: unreadable state fails closed (rc=$rc)" eval '[[ $rc == 1 ]] && grep -q "cannot read the Railway services" "$work/health.out"'

# ---------------------------------------------------------------- 17c. break-glass redeployment
# break-glass-redeploy.sh, run from an operator's machine when cd-saas.yml cannot be: changes nothing
# without --execute and the project name, accepts only a plan that changes the images of web and
# gateway, never prints a secret, and its Railway API fallback stops at the first failed deployment.
echo "== 17c. break-glass-redeploy.sh"
bg_image() { printf 'ghcr.io/gitfacet/gitfacet-%s@sha256:%s' "$1" "$(printf "$2%.0s" {1..64})"; }
bg_web_old=$(bg_image web 2) bg_web_new=$(bg_image web 4) bg_web_dead=$(bg_image web d)
bg_gw_old=$(bg_image gateway-saas 1) bg_gw_new=$(bg_image gateway-saas 3)
cat >"$fake_bin/bg-tofu" <<'FAKETOFU'
#!/usr/bin/env bash
# Fake tofu: `show -json <plan>` answers BG_PLAN, `show -json` the state BG_STATE; calls are logged.
echo "$*" >>"${BG_LOG:?}"
case "$*" in
  "version -json") jq -n --arg v "${BG_TOFU_VERSION:?}" '{terraform_version: $v}' ;;
  *" output "*"deployed_images") jq -n --arg w "$BG_WEB_OLD" --arg g "$BG_GW_OLD" '{web: $w, gateway: $g}' ;;
  *" show -json") cat "$BG_STATE" ;;
  *" show "*"-json "*) cat "$BG_PLAN" ;;
  *" plan "*) if [[ -n ${BG_PLAN_FAILS:-} ]]; then echo "Error: $RAILWAY_API_TOKEN refused by $PG_CONN_STR"; exit 1; fi ;;
  *" init "* | *" apply "*) echo "module.railway.railway_service.web: fake" ;;
  *) echo "fake tofu: unexpected call: $*" >&2; exit 1 ;;
esac
FAKETOFU
chmod +x "$fake_bin/bg-tofu"
# shellcheck disable=SC2016 # expanded by the generated script
printf '#!/usr/bin/env bash\necho "smoke $*" >>"%s"\nexit "${BG_SMOKE_RC:-0}"\n' "$work/bg.log" >"$work/bg-smoke.sh"
railway_state "$work/bg-state.json" svc-status-SUCCESS-gateway svc-status-SUCCESS-web
bg_plan() { # bg_plan <jq filter changing the accepted plan>
  jq -n --arg wo "$bg_web_old" --arg wn "$bg_web_new" --arg go "$bg_gw_old" --arg gn "$bg_gw_new" '
    def service($name; $old; $new): {address: "module.railway.railway_service.\($name)", mode: "managed", type: "railway_service",
      change: ({variables: {PORT: "1"}, secret_variable_names: ["A", "B"], live_changes: [],
          deploy: {registry_credentials: {password: "canary-plan"}}} as $s
        | {actions: ["update"], before: ($s + {source: {image: {image: $old}}}), after: ($s + {source: {image: {image: $new}}}), after_unknown: {}})};
    {format_version: "1.2", errored: false, resource_changes: [service("web"; $wo; $wn), service("gateway"; $go; $gn),
      {address: "module.railway.railway_database.postgres", mode: "managed", change: {actions: ["no-op"]}}]}' | jq "$1" >"$work/bg-plan.json"
}
bg() { # bg <arguments…> -> output in $work/bg.out, rc in $rc, fake tofu and smoke calls in $work/bg.log
  : >"$work/bg.log"
  env RAILWAY_API_TOKEN=canary-railway RAILWAY_WORKSPACE_ID=ws-break-glass PG_CONN_STR=postgres://u:canary-pg@db.test/state \
    CLOUDFLARE_API_TOKEN=canary-cloudflare CLOUDFLARE_ZONE_ID=z GHCR_PULL_USERNAME=u GHCR_PULL_TOKEN=canary-ghcr \
    BETTER_AUTH_SECRET=canary-auth GH_APP_ID=1 GH_APP_PRIVATE_KEY=canary-key \
    TOFU="$fake_bin/bg-tofu" BG_LOG="$work/bg.log" BG_PLAN="$work/bg-plan.json" BG_STATE="$work/bg-state.json" \
    BG_WEB_OLD="$bg_web_old" BG_GW_OLD="$bg_gw_old" BG_TOFU_VERSION="$(sed -n 's/^OPENTOFU_VERSION=//p' "$root/infra/versions.tofu.env")" \
    BREAK_GLASS_SMOKE="$work/bg-smoke.sh" BREAK_GLASS_POLL_INTERVAL=0 \
    bash "$root/infra/scripts/break-glass-redeploy.sh" "$@" >"$work/bg.out" 2>&1 && rc=0 || rc=$?
  ! grep -q canary "$work/bg.out" || ko "break-glass: a secret was printed by: $*"
}
bg_confirm=(--execute --confirm gitfacet-saas-prod)
bg_applied() { grep -q ' apply ' "$work/bg.log"; }
bg_mutations() { since "$n" | jq -sc '[.[] | select(.kind == "mutation") | .operation]'; }

n=$(ncalls)
bg --web-image "$bg_web_new" --gateway-image "$bg_gw_new" --offline
check "break-glass: offline dry run accepted, nothing contacted (rc=$rc)" test "$rc" = 0 -a "$(ncalls)" = "$n" -a "$(grep -vc 'version -json' "$work/bg.log")" = 0
bg_usage=''
for args in "" "--web-image $bg_gw_new" "--gateway-image $bg_web_new" "--web-image ghcr.io/gitfacet/gitfacet-web:latest" \
  "--web-image $bg_web_new --execute" "--web-image $bg_web_new --execute --confirm gitfacet-saas" \
  "--web-image $bg_web_new --dry-run ${bg_confirm[*]}" "--web-image $bg_web_new --env demo" "--web-image $bg_web_new --method ssh"; do
  # shellcheck disable=SC2086 # one word per argument
  bg $args
  bg_usage+="$rc "
done
check "break-glass: swapped or tag-only images, execution without the exact project name, unknown values: usage error" \
  test "$bg_usage" = "64 64 64 64 64 64 64 64 64 "
check "break-glass: usage errors contact nothing" test "$(ncalls)" = "$n"

bg_plan .
bg --web-image "$bg_web_new" --gateway-image "$bg_gw_new"
# shellcheck disable=SC2016 # expanded by eval
check "break-glass: dry run is the default, shows old and new images, applies nothing (rc=$rc)" \
  eval '[[ $rc == 0 ]] && grep -Fq "web: $bg_web_old -> $bg_web_new" "$work/bg.out" && grep -Fq "gateway: $bg_gw_old -> $bg_gw_new" "$work/bg.out" && ! bg_applied && ! grep -q "^smoke" "$work/bg.log"'
# shellcheck disable=SC2016 # expanded by eval
check "break-glass: dry run takes no state lock and creates no state" \
  eval 'grep -q " plan .*-lock=false" "$work/bg.log" && grep -q " init .*skip_schema_creation=true" "$work/bg.log"'
bg --web-image "$bg_web_new" --gateway-image "$bg_gw_new" "${bg_confirm[@]}"
# shellcheck disable=SC2016 # expanded by eval
check "break-glass: --execute applies the checked plan file, then runs the smoke check (rc=$rc)" \
  eval '[[ $rc == 0 ]] && grep -Eq " apply .*/plan\.bin$" "$work/bg.log" && [[ $(tail -n 1 "$work/bg.log") == "smoke https://git.gitfacet.com https://gitfacet.com/api/auth gfct" ]]'
BG_SMOKE_RC=1 bg --web-image "$bg_web_new" --gateway-image "$bg_gw_new" "${bg_confirm[@]}"
check "break-glass: redeployed but not answering: exit 3 (rc=$rc)" test "$rc" = 3
BG_PLAN_FAILS=1 bg --web-image "$bg_web_new" "${bg_confirm[@]}"
# shellcheck disable=SC2016 # expanded by eval
check "break-glass: OpenTofu error shown with secrets masked, nothing applied (rc=$rc)" \
  eval '[[ $rc == 1 ]] && grep -Fq "Error: *** refused by" "$work/bg.out" && ! bg_applied'

bg_refused_for() { [[ $rc == 1 ]] && grep -Fq "$1" "$work/bg.out" && ! bg_applied; }
bg_refused() { # bg_refused <label> <jq filter> <reason>
  bg_plan "$2"
  bg --web-image "$bg_web_new" --gateway-image "$bg_gw_new" "${bg_confirm[@]}"
  check "break-glass: plan refused: $1 (rc=$rc)" bg_refused_for "$3"
}
bg_refused "a deployment variable missing on this machine" 'del(.resource_changes[0].change.after.variables.PORT)' 'would also change variables (PORT)'
bg_refused "a secret missing on this machine" '.resource_changes[0].change.after.secret_variable_names = ["A"]' 'would also change secret variables -B'
bg_refused "another registry token" '.resource_changes[1].change.after.deploy.registry_credentials.password = "canary-other"' 'would also change deploy (registry_credentials)'
bg_refused "an image other than the requested one" '.resource_changes[0].change.after.source.image.image = "x"' 'the planned image is not the requested one'
bg_refused "a value unknown until the apply" '.resource_changes[0].change.after_unknown = {variables: true}' 'variables is unknown until the apply'
bg_refused "a service replaced" '.resource_changes[1].change.actions = ["delete", "create"]' 'only an in-place update is accepted'
bg_refused "another resource changed" '.resource_changes[2].change.actions = ["update"]' 'only web and gateway may change'
bg_refused "a service absent from the plan" 'del(.resource_changes[1])' 'railway_service.gateway: not in the plan'
bg_refused "an errored plan" '.errored = true' 'not a complete plan'

n=$(ncalls)
bg --method railway-api --web-image "$bg_web_new" --gateway-image "$bg_gw_new"
# shellcheck disable=SC2016 # expanded by eval
check "break-glass railway-api: dry run reads the current images and mutates nothing (rc=$rc)" \
  eval '[[ $rc == 0 && $(bg_mutations) == "[]" ]] && grep -Fq "web: $bg_web_old -> $bg_web_new" "$work/bg.out"'
n=$(ncalls)
bg --method railway-api --web-image "$bg_web_dead" --gateway-image "$bg_gw_new" "${bg_confirm[@]}"
# shellcheck disable=SC2016 # expanded by eval
check "break-glass railway-api: web fails, the gateway is not touched (rc=$rc)" \
  eval '[[ $rc == 1 && $(bg_mutations) == "[\"ServiceInstanceUpdate\",\"ServiceInstanceDeployV2\"]" ]] && grep -q "web: deployment .* is FAILED" "$work/bg.out" && [[ ! -s $work/bg.log ]]'
n=$(ncalls)
bg --method railway-api --web-image "$bg_web_new" --gateway-image "$bg_gw_new" "${bg_confirm[@]}"
# shellcheck disable=SC2016 # expanded by eval
check "break-glass railway-api: both services redeployed, smoke check, state warning (rc=$rc)" \
  eval '[[ $rc == 0 && $(bg_mutations) == "[\"ServiceInstanceUpdate\",\"ServiceInstanceDeployV2\",\"ServiceInstanceUpdate\",\"ServiceInstanceDeployV2\"]" ]] && grep -q "state still records the previous images" "$work/bg.out" && grep -q "^smoke" "$work/bg.log"'
bg --method railway-api --web-image "$bg_web_new"
# shellcheck disable=SC2016 # expanded by eval
check "break-glass railway-api: the new image is the one recorded on Railway" eval 'grep -Fq "web: $bg_web_new -> $bg_web_new" "$work/bg.out"'

# ---------------------------------------------------------------- 19. Railway inventory
# railway-inventory.sh against the mock: readable table, one read-only query with no secret-bearing
# field, and an API error fails without printing the token. Then the infra-ci.yml gating: the
# inventory job runs only on a manual dispatch that asks for it, and such a dispatch runs nothing else.
echo "== 19. railway-inventory.sh and infra-ci.yml inventory gating"
inv=$root/infra/scripts/railway-inventory.sh
n=$(ncalls)
query_text=$("$inv" --print-query)
check "--print-query sends no request" test "$(ncalls)" = "$n"
check "query is a single read-only query" grep -Eq '^query Inventory\(' <<<"$query_text"
no_secret_fields() { ! grep -Eqiw 'variables|mutation|meta|config|token|verificationToken' <<<"$query_text"; }
check "query text has no variables, meta, config or token field and no mutation" no_secret_fields
n=$(ncalls)
rc=0
inv_out=$(RAILWAY_WORKSPACE_ID=ws-inventory GITHUB_STEP_SUMMARY=$work/inventory-summary.md "$inv" 2>&1) || rc=$?
check "inventory succeeds (rc=$rc)" test "$rc" = 0
check "exactly one Railway call, a query named Inventory" \
  test "$(since "$n" | jq -sc 'map({kind, operation})')" = '[{"kind":"query","operation":"Inventory"}]'
# shellcheck disable=SC2016 # literal backticks of the expected Markdown, and $1 of the child shell
check "project heading and id" grep -Fq '## Project `gitfacet-saas`' <<<"$inv_out"
# shellcheck disable=SC2016 # literal backticks of the expected Markdown, and $1 of the child shell
check "table row: custom domain with its DNS target, verification and deployment" grep -Fq \
  '| production | web | image `ghcr.io/gitfacet/gitfacet-web:abc` | `web-production.up.railway.app` | `gitfacet.com`: DNS_RECORD_TYPE_CNAME gitfacet.com -> `kwcn3rg7.up.railway.app`' <<<"$inv_out"
# shellcheck disable=SC2016 # literal backticks of the expected Markdown, and $1 of the child shell
check "table row: repository source and no deployment" grep -Fq \
  '| staging | web | repo `gitfacet/gitfacet` | - | - | none |' <<<"$inv_out"
# shellcheck disable=SC2016 # literal backticks of the expected Markdown, and $1 of the child shell
check "service without instance reported" grep -Fq 'services with no instance in any environment: `orphan`' <<<"$inv_out"
# shellcheck disable=SC2016 # literal backticks of the expected Markdown, and $1 of the child shell
check "volume with its mount" grep -Fq 'Volumes: `git-acl-cache` (`v-gateway_cache`, created 2026-12-01 10:03) production: web at `/cache`' <<<"$inv_out"
check "same report appended to GITHUB_STEP_SUMMARY" test "$(cat "$work/inventory-summary.md")" = "$inv_out"
rc=0
inv_err=$(RAILWAY_API_TOKEN=canary-token-5f3a RAILWAY_WORKSPACE_ID=ws-denied "$inv" 2>&1) || rc=$?
check "API error: non-zero exit (rc=$rc)" test "$rc" != 0
check "API error: message printed" grep -Fq 'Not Authorized' <<<"$inv_err"
# shellcheck disable=SC2016 # literal backticks of the expected Markdown, and $1 of the child shell
check "API error: token never printed" bash -c '! grep -Fq canary-token-5f3a <<<"$1"' _ "$inv_err"
if ! python3 -c 'import yaml' 2>/dev/null && ! command -v ruby >/dev/null; then
  echo "SKIP   infra-ci inventory gating: neither PyYAML nor ruby available to read YAML"
else
  inv_gating=$(python3 - "$wf/infra-ci.yml" <<'PY3'
import json, re, subprocess, sys

try:  # same fallback as tests/ci/verify-dist-and-workflows.sh
    import yaml
    wf = yaml.safe_load(open(sys.argv[1], encoding="utf-8"))
except ImportError:
    wf = json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", sys.argv[1]], text=True))
jobs = wf["jobs"]

def evaluate(expr, ctx):
    expr = str(expr).strip()
    if expr.startswith("${{") and expr.endswith("}}"):
        expr = expr[3:-2]
    py = re.sub(r"'[^']*'|[A-Za-z_][\w-]*(?:\.[\w-]+)+(?!\()",
                lambda m: m.group(0) if m.group(0).startswith("'") else "ctx(%r)" % m.group(0), expr)
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"!(?!=)", " not ", py)
    # Not cancelled; needs.<job>.result as GitHub reports it for a job that ran or was skipped.
    py = py.replace("cancelled()", "False")
    return bool(eval(py, {"ctx": lambda k: ctx.get(k)}))

def run(ctx):
    result = {}
    for j, job in jobs.items():  # declaration order is topological in this file
        cond = str(job.get("if", ""))
        if any(f in cond for f in ("always()", "failure()")):
            raise SystemExit("unexpected status function in %s" % j)
        deps = job.get("needs", [])
        deps = [deps] if isinstance(deps, str) else deps
        job_ctx = dict(ctx, **{"needs.%s.result" % d: "success" if result[d] else "skipped" for d in deps})
        # A condition with cancelled() runs whatever its needs concluded (GitHub semantics).
        ok = ("cancelled()" in cond or all(result[d] for d in deps)) and ("if" not in job or evaluate(cond, job_ctx))
        result[j] = ok
    return sorted(j for j, ok in result.items() if ok)

base = {"github.repository": "gitfacet/gitfacet", "github.ref": "refs/heads/feature"}
pr = dict(base, **{"github.event_name": "pull_request",
                   "github.event.pull_request.head.repo.full_name": "gitfacet/gitfacet"})
scenarios = [
    ("pull request", pr, ["plan", "verify"]),
    ("pull request from a fork", dict(pr, **{"github.event.pull_request.head.repo.full_name": "x/y"}), ["verify"]),
    # No plan on the push to main: the pull request plan already covered it.
    ("push to main", dict(base, **{"github.event_name": "push", "github.ref": "refs/heads/main"}), ["verify"]),
    ("dispatch, defaults", dict(base, **{"github.event_name": "workflow_dispatch", "inputs.apply": "none",
                                          "inputs.inventory": False}), ["plan", "verify"]),
    ("dispatch apply on main", dict(base, **{"github.event_name": "workflow_dispatch", "github.ref": "refs/heads/main",
                                              "inputs.apply": "apex-bridge", "inputs.inventory": False}),
     ["apply-apex-bridge", "plan", "verify"]),
    ("dispatch inventory", dict(base, **{"github.event_name": "workflow_dispatch", "inputs.apply": "none",
                                          "inputs.inventory": True}), ["inventory"]),
    ("dispatch inventory and apply on main", dict(base, **{"github.event_name": "workflow_dispatch",
                                                            "github.ref": "refs/heads/main", "inputs.apply": "apex-bridge",
                                                            "inputs.inventory": True}), ["inventory"]),
    ("dispatch inventory and apex-bridge rollback on main", dict(base, **{"github.event_name": "workflow_dispatch",
                                                                           "github.ref": "refs/heads/main",
                                                                           "inputs.apply": "apex-bridge",
                                                                           "inputs.apex_mode": "pages",
                                                                           "inputs.inventory": True}), ["inventory"]),
    # A stray inventory input on another event must not start the job.
    ("push with inventory set", dict(base, **{"github.event_name": "push", "inputs.inventory": True}), ["verify"]),
]
failures = ["%s: ran %s, expected %s" % (name, got, want)
            for name, ctx, want in scenarios if (got := run(ctx)) != want]
inv = jobs["inventory"]
if inv.get("permissions") != {"contents": "read"}:
    failures.append("inventory: permissions must be exactly contents: read")
if "environment" in inv or "needs" in inv:
    failures.append("inventory: no GitHub environment and no needs")
if set(inv.get("env", {})) != {"RAILWAY_API_TOKEN"}:
    failures.append("inventory: only RAILWAY_API_TOKEN in its environment")
if [s.get("run") for s in inv["steps"] if "run" in s] != ["bash infra/scripts/railway-inventory.sh"]:
    failures.append("inventory: must only run railway-inventory.sh")
print("\n".join(failures) if failures else "ok")
PY3
  ) || inv_gating="evaluator crashed: $inv_gating"
  check "infra-ci.yml: inventory only on its manual dispatch, which runs nothing else (9 scenarios)" test "$inv_gating" = ok
  if [[ $inv_gating != ok ]]; then while IFS= read -r line; do echo "  $line"; done <<<"$inv_gating"; fi
fi

# ---------------------------------------------------------------- 20. demo deployment
# The open-source demo root remains frozen and is covered by offline plans. Decommissioning is a
# separate approved change. Planned on a copy of the root
# (local state, no refresh, no request): image source with registry credentials, wait for a healthy
# deployment, no setting Railway drops (build, restart_policy_max_retries), and GITHUB_TOKEN kept as
# set in Railway until DEMO_GITHUB_TOKEN exists, then managed without its value in the plan.
echo "== 20. demo deployment: private image applied by OpenTofu"
demo=$work/oss-demo
mkdir -p "$demo"
for f in "$root/infra/envs/oss-demo"/*.tf; do
  [[ $(basename "$f") == backend.tf ]] && continue
  sed "s#\"../../modules/#\"$root/infra/modules/#" "$f" >"$demo/$(basename "$f")"
done
cp "$root/infra/envs/oss-demo/.terraform.lock.hcl" "$demo/"
demo_image=ghcr.io/gitfacet/gitfacet-gateway-oss@sha256:3333333333333333333333333333333333333333333333333333333333333333
jq -n --arg cf "$CLOUDFLARE_API_URL" --arg img "$demo_image" '{
  cloudflare_api_url: $cf, cloudflare_api_token: "dry-run-token-0000000000000000000000000000",
  cloudflare_zone_id: "0123456789abcdef0123456789abcdef", railway_token: "dry-run", manage_github: false,
  demo_github_repo: "gitfacet/demo", gateway_image: $img,
  ghcr_pull_username: "dry-run-user", ghcr_pull_token: "dry-run-pull"}' >"$demo/dry.tfvars.json"
dt() { "$tofu_bin" -chdir="$demo" "$@" -no-color >>"$work/tofu.log" 2>&1; }
check "oss-demo: tofu init (local state)" dt init -input=false -lockfile=readonly
n=$(ncalls)
check "oss-demo: plan without DEMO_GITHUB_TOKEN" dt plan -refresh=false -input=false -var-file=dry.tfvars.json -out=keep.plan
check "oss-demo: plan with DEMO_GITHUB_TOKEN" dt plan -refresh=false -input=false -var-file=dry.tfvars.json \
  -var demo_github_token=ghp_canary_demo_7c1e -out=managed.plan
check "oss-demo: planning sends no request" test "$(ncalls)" = "$n"
gateway_after() { "$tofu_bin" -chdir="$demo" show -json "$1" 2>>"$work/tofu.log" |
  jq -c '.resource_changes[] | select(.address == "railway_service.gateway") | .change.after'; }
keep=$(gateway_after keep.plan)
managed=$(gateway_after managed.plan)
check "oss-demo: gateway runs the frozen image, pulled with the GHCR credentials" test "$(jq -c \
  '[.source.image.image, .source.empty, .source.github, .deploy.registry_credentials]' <<<"$keep")" = \
  "[\"$demo_image\",null,null,{\"password\":\"dry-run-pull\",\"username\":\"dry-run-user\"}]"
check "oss-demo: apply waits for a healthy deployment (/ready)" test "$(jq -c \
  '[.wait_for_deployment.timeout, .deploy.healthcheck_path, .deploy.restart_policy_type]' <<<"$keep")" = '["15m","/ready","ON_FAILURE"]'
check "oss-demo: the builder Railway keeps (DOCKERFILE), no setting Railway drops (restart_policy_max_retries)" test "$(jq -c \
  '[.build, .deploy.restart_policy_max_retries]' <<<"$keep")" = '[{"build_command":null,"build_environment":null,"builder":"DOCKERFILE","dockerfile_path":null,"nixpacks_config_path":null,"nixpacks_version":null,"railpack_version":null,"watch_patterns":null},null]'
check "oss-demo: without DEMO_GITHUB_TOKEN, GITHUB_TOKEN is preserved as set in Railway" \
  test "$(jq -c '.preserve_variables' <<<"$keep")" = '["GITHUB_TOKEN"]'
check "oss-demo: with DEMO_GITHUB_TOKEN, nothing is preserved" test "$(jq -c '.preserve_variables' <<<"$managed")" = '[]'
check "oss-demo: without DEMO_GITHUB_TOKEN, no secret version (plan unchanged)" test "$(jq -c '.secret_variables_version' <<<"$keep")" = null
check "oss-demo: with DEMO_GITHUB_TOKEN, the secret version is its SHA-256 (a new token is sent again)" \
  test "$(jq -r '.secret_variables_version' <<<"$managed")" = "$(printf '%s' ghp_canary_demo_7c1e | str_sha256)"
check "oss-demo: the token never shows in the plan text" plan_text_omits "$demo" managed.plan ghp_canary_demo_7c1e

# ---------------------------------------------------------------- 21. stress environment
# The stress root uses an ephemeral OIDC service and deterministic locally signed identities.
echo "== 21. Railway domain switch, stress environment and stress.yml"
railway_addresses() { # <plan dir> <plan file>
  "$tofu_bin" -chdir="$1" show -json "$2" 2>>"$work/tofu.log" |
    jq -c '[.resource_changes[] | select(.address | startswith("module.railway.")) | .address] | sort'
}
custom_addresses='["module.railway.railway_custom_domain.gateway","module.railway.railway_custom_domain.web","module.railway.railway_database.postgres","module.railway.railway_service.gateway","module.railway.railway_service.web","module.railway.railway_volume.gateway_cache","module.railway.random_password.github_state_secret","module.railway.random_password.internal_api_secret"]'
for env in staging prod; do
  dir=$work/first-deploy-$env
  check "$env: custom domain mode keeps the module's resource addresses (no index, no service domain)" \
    test "$(railway_addresses "$dir" cdn-true.plan)" = "$custom_addresses"
  check "$env: no gateway memory limit unless asked (Railway plan limits kept)" test "$("$tofu_bin" -chdir="$dir" show -json cdn-true.plan 2>>"$work/tofu.log" |
    jq -c '.resource_changes[] | select(.address == "module.railway.railway_service.gateway") | .change.after.deploy.limit_override')" = null
done

# The railway fixture remains a provider contract check.
rf=$work/railway-fixture
mkdir -p "$rf"
sed "s#\"../../modules/#\"$root/infra/modules/#" "$root/infra/tests/railway-fixture/main.tf" >"$rf/main.tf"
cp "$root/infra/tests/railway-fixture/.terraform.lock.hcl" "$rf/"
rft() { "$tofu_bin" -chdir="$rf" "$@" -no-color >>"$work/tofu.log" 2>&1; }
check "railway-fixture: tofu init (local state)" rft init -input=false -lockfile=readonly
n=$(ncalls)
check "railway-fixture: plan with domain_mode = railway" rft plan -refresh=false -input=false -out=railway.plan
rf_json=$("$tofu_bin" -chdir="$rf" show -json railway.plan 2>>"$work/tofu.log" || echo '{}')
check "railway-fixture: Railway-provided domains on the given subdomains, no custom domain" jq -e '
  ([.resource_changes[] | select(.type == "railway_custom_domain")] | length == 0) and
  ([.resource_changes[] | select(.type == "railway_service_domain") | {(.name): [.change.after.subdomain, .change.after.target_port]}] | add ==
    {web: ["gitfacet-fixture-web", 3000], gateway: ["gitfacet-fixture-git", 8080]})' <<<"$rf_json"
check "railway-fixture: no DNS record and no web custom domain for apex-bridge" \
  jq -e '.planned_values.outputs.dns_records.value == {} and .planned_values.outputs.web_domain.value == null' <<<"$rf_json"
check "railway-fixture: gateway memory limit passed to Railway" jq -e '.resource_changes[] |
  select(.address == "module.railway.railway_service.gateway") | .change.after.deploy.limit_override.memory_bytes == 2147483648' <<<"$rf_json"

# The stress root has no legacy provider resources. It starts a tiny pinned Python OIDC service alongside the
# gateway while active, and both services are removed by the guarded inactive plan.
st=$work/stress
mkdir -p "$st"
for f in "$root/infra/envs/stress"/*.tf; do
  [[ $(basename "$f") == backend.tf ]] && continue
  sed "s#\"../../modules/#\"$root/infra/modules/#" "$f" >"$st/$(basename "$f")"
done
cp "$root/infra/envs/stress/.terraform.lock.hcl" "$st/"
stress_image=ghcr.io/gitfacet/gitfacet-gateway-oss@sha256:6666666666666666666666666666666666666666666666666666666666666666
stress_jwks='{"keys":[{"kty":"RSA","alg":"RS256","use":"sig","kid":"stress-dry-run","n":"AQ","e":"AQAB"}]}'
jq -n --arg img "$stress_image" --arg jwks "$stress_jwks" '{railway_token: "dry-run", oidc_jwks_json: $jwks,
  ghcr_pull_username: "dry-run-user", ghcr_pull_token: "dry-run-pull", fixture_token: "ghp_canary_stress_5d2a"}' >"$st/dry.tfvars.json"
stt() { "$tofu_bin" -chdir="$st" "$@" -no-color >>"$work/tofu.log" 2>&1; }
check "stress: tofu init (local state)" stt init -input=false -lockfile=readonly
n=$(ncalls)
check "stress: plan with active = false" stt plan -refresh=false -input=false -var-file=dry.tfvars.json -out=idle.plan
check "stress: plan with active = true" stt plan -refresh=false -input=false -var-file=dry.tfvars.json \
  -var active=true -var "gateway_image=$stress_image" -out=run.plan
check "stress: planning sends no request" test "$(ncalls)" = "$n"
st_json() { "$tofu_bin" -chdir="$st" show -json "$1" 2>>"$work/tofu.log" || echo '{}'; }
idle=$(st_json idle.plan)
run=$(st_json run.plan)
check "stress: idle has the protected project and no running service" jq -e '
  ([.resource_changes[] | select(.type == "railway_project") | .change.after | [.name, .workspace_id]] == [["gitfacet-stress", "0bd3c23c-5f19-401e-9671-801c378e8e30"]]) and
  ([.resource_changes[] | select(.type == "railway_service" or .type == "railway_service_domain")] | length == 0)' <<<"$idle"
added=$(jq -r '[.resource_changes[] | select(.type == "railway_service" or .type == "railway_service_domain") | .address] | sort | join(" ")' <<<"$run")
check "stress: active adds OIDC and gateway services and domains" test "$added" = "railway_service.gateway railway_service.oidc railway_service_domain.gateway railway_service_domain.oidc"
check "stress: OIDC service is pinned, small and serves JWKS" jq -e '
  .resource_changes[] | select(.address == "railway_service.oidc") | .change.after |
  (.source.image.image | startswith("docker.io/library/python:3.12-alpine@sha256:")) and
  .deploy.limit_override.memory_bytes == 268435456 and .deploy.limit_override.cpu == 0.5 and
  .deploy.healthcheck_path == "/healthz" and (.deploy.start_command | contains("jwks.json"))' <<<"$run"
check "stress: gateway uses ephemeral issuer and fixed audience" jq -e '
  .resource_changes[] | select(.address == "railway_service.gateway") | .change.after |
  .variables.IDENTITY_PROVIDER == "oidc" and .variables.OIDC_ISSUER == "https://gitfacet-stress-oidc.up.railway.app" and
  .variables.OIDC_AUDIENCES == .variables.PUBLIC_URL and .variables.PUBLIC_URL == "https://gitfacet-stress-gateway.up.railway.app" and
  .variables.GITHUB_REPO == "gitfacet/stress-fixture" and .variables.GITACL_PUSHES_PER_MINUTE == "600"' <<<"$run"
# shellcheck disable=SC2016 # variables are evaluated inside the child shell
check "stress: no legacy provider declaration remains" bash -c '! grep -Rqi buildwithdeck "$1"/*.tf "$1"/.terraform.lock.hcl' _ "$root/infra/envs/stress"
check "stress: no fixture token in plan text" plan_text_omits "$st" run.plan ghp_canary_stress_5d2a

stress_isolated() {
  grep -Fq 'schema_name = "stress"' "$root/infra/envs/stress/backend.tf" &&
    [[ $(grep -h 'schema_name' "$root"/infra/envs/*/backend.tf | sort | uniq -d) == '' ]] &&
    grep -Fq 'prevent_destroy = true' "$root/infra/envs/stress/main.tf" &&
    ! grep -Eq 'terraform_remote_state|gitfacet-saas|gitfacet-saas-prod|gitfacet-oss-demo' "$root"/infra/envs/stress/*.tf
}
check "stress: own state schema, protected project and no other root" stress_isolated

# The teardown guard permits only the four service/domain removals.
guard_plan() { jq -n --argjson c "$1" '{resource_changes: [$c | to_entries[] | {address: .key, change: {actions: .value}}]}' >"$work/guard-plan.json"; echo "$work/guard-plan.json"; }
guard_rc() { local rc=0; bash "$root/infra/scripts/stress-teardown-guard.sh" "$(guard_plan "$1")" >/dev/null 2>&1 || rc=$?; echo "$rc"; }
check "stress-teardown-guard.sh: removing OIDC and gateway services accepted" test "$(guard_rc \
  '{"railway_service.gateway":["delete"],"railway_service_domain.gateway":["delete"],"railway_service.oidc":["delete"],"railway_service_domain.oidc":["delete"],"railway_project.this":["no-op"]}')" = 0
check "stress-teardown-guard.sh: removing the project refused" test "$(guard_rc '{"railway_service.gateway":["delete"],"railway_project.this":["delete"]}')" = 1
check "stress-teardown-guard.sh: creating or replacing anything refused" test "$(guard_rc '{"railway_project.this":["create"]}')$(guard_rc '{"railway_service.oidc":["delete","create"]}')$(guard_rc '{"random.foo":["delete"]}')" = 111
check "stress-teardown-guard.sh: an empty plan accepted" test "$(guard_rc '{}')" = 0

# The seed path writes deterministic OIDC identities with verified email addresses.
seed_dir=$work/stress-seed
mkdir -p "$seed_dir"
git init -q --bare "$seed_dir/target.git"
seed_rc=0
env LOAD_WORK="$seed_dir/work" LOAD_PROFILE=small STRESS_REPO=gitfacet/stress-fixture \
  STRESS_OIDC_ISSUER=https://stress-dry-run-oidc.example STRESS_FIXTURE_TOKEN=dry-run STRESS_PUSH_URL="$seed_dir/target.git" \
  bash "$root/tests/e2e/load/remote.sh" seed >"$seed_dir/seed.log" 2>&1 || seed_rc=$?
seed_bound() {
  [[ $seed_rc == 0 ]] && git -C "$seed_dir/target.git" show main:.org/users.yaml >"$seed_dir/users.yaml" &&
    grep -Fq 'iss: https://stress-dry-run-oidc.example' "$seed_dir/users.yaml" &&
    grep -Fq 'sub: user_u01' "$seed_dir/users.yaml" &&
    grep -Fq 'email: u01@stress.gitfacet.test' "$seed_dir/users.yaml" &&
    ! grep -Fq 'admin: true' "$seed_dir/users.yaml" &&
    # The repository admin is granted in the root .permissions (ADR-019).
    grep -Fxq '  admin: admin' < <(git -C "$seed_dir/target.git" show main:.permissions)
}
check "remote.sh seed: deterministic OIDC identities with verified emails" seed_bound
check "remote.sh seed: one commit on top of the generated dataset" test "$(git -C "$seed_dir/target.git" rev-list --count main 2>/dev/null)" = 22
# shellcheck disable=SC2016 # literal command text is matched in the script
check "remote.sh run: local RS256 signer and required claims are present" \
  grep -Fq 'openssl dgst -sha256 -sign "$STRESS_OIDC_PRIVATE_KEY"' "$root/tests/e2e/load/remote.sh"

# stress.yml: manual dispatch, own root, ephemeral key, no legacy provider and secrets scoped per step.
if ! python3 -c 'import yaml' 2>/dev/null && ! command -v ruby >/dev/null; then
  echo "SKIP   stress.yml invariants: neither PyYAML nor ruby available to read YAML"
else
  stress_wf=$(python3 - "$wf" <<'PY6'
import glob, json, os, re, subprocess, sys

def load(path):
    try:
        import yaml
        return yaml.safe_load(open(path, encoding="utf-8"))
    except ImportError:
        return json.loads(subprocess.check_output(["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", path], text=True))
wf_dir = sys.argv[1]
path = os.path.join(wf_dir, "stress.yml")
text = open(path, encoding="utf-8").read()
wf = load(path)
failures = []
if list(wf.get("on", wf.get(True))) != ["workflow_dispatch"]: failures.append("trigger: workflow_dispatch only")
if wf.get("permissions") != {}: failures.append("workflow permissions: none by default")
jobs = wf["jobs"]; build, stress = jobs["build"], jobs["stress"]
for name, job in jobs.items():
    if job.get("if") != "github.ref == 'refs/heads/main'": failures.append(f"{name}: runs from main only")
if build.get("permissions") != {"contents":"read", "packages":"write"} or "environment" in build: failures.append("build permissions")
if stress.get("permissions") != {"contents":"read"} or stress.get("environment") != "stress": failures.append("stress permissions/environment")
if "STRESS_OIDC_ISSUER" not in text or "openssl genpkey" not in text or "TF_VAR_oidc_jwks_json" not in text: failures.append("stress.yml: ephemeral OIDC key")
if "dir=infra/envs/stress" not in text or "tofu destroy" in text: failures.append("stress root or destroy")
for m in re.finditer(r"-chdir=(\S+)", text):
    if m.group(1).strip('"') not in ("infra/envs/stress", "$dir"): failures.append("tofu on another root")
down = [s for s in stress.get("steps", []) if "active=false -out=down.bin" in str(s.get("run", ""))]
if not down or "always()" not in str(down[0].get("if", "")) or str(down[0]["run"]).index("stress-teardown-guard.sh") > str(down[0]["run"]).index("apply"): failures.append("teardown guard")
load_steps = [s for s in stress.get("steps", []) if "remote.sh run" in str(s.get("run", ""))]
if not load_steps or load_steps[0].get("timeout-minutes", 0) >= stress.get("timeout-minutes", 0): failures.append("load timeout")
def secrets_of(step): return sorted(set(re.findall(r"secrets\.(\w+)", json.dumps(step.get("env", {})))))
expected = {
    "create-tfstate-db.sh": ["RAILWAY_API_TOKEN"],
    "tofu -chdir=infra/envs/stress apply -auto-approve -lock-timeout=10m -no-color -var active=false": ["RAILWAY_API_TOKEN"],
    "remote.sh seed": ["STRESS_FIXTURE_TOKEN"],
    "-var active=true": ["GHCR_PULL_TOKEN", "RAILWAY_API_TOKEN", "STRESS_FIXTURE_TOKEN"],
    "remote.sh run": [],
    "active=false -out=down.bin": ["RAILWAY_API_TOKEN"],
}
steps = stress.get("steps", [])
for marker, want in expected.items():
    hit = [s for s in steps if marker in str(s.get("run", ""))]
    if len(hit) != 1 or secrets_of(hit[0]) != want: failures.append(f"secret scope for {marker}")
if any("secrets." in str(v) for v in stress.get("env", {}).values()): failures.append("job-level secret")
for name in os.listdir(wf_dir):
    if name != "stress.yml" and re.search(r'-chdir="?infra/envs/stress', open(os.path.join(wf_dir, name), encoding="utf-8").read()): failures.append(name + " runs stress")
print("\n".join(failures) if failures else "ok")
PY6
  ) || stress_wf="evaluator crashed: $stress_wf"
  check "stress.yml: ephemeral OIDC, own root, guarded teardown, no legacy provider and scoped secrets" test "$stress_wf" = ok
  if [[ $stress_wf != ok ]]; then while IFS= read -r line; do echo "  $line"; done <<<"$stress_wf"; fi
fi

echo "== 22. railway-pg-backup-status.sh against the mock"
pg_status=$root/infra/scripts/railway-pg-backup-status.sh
n=$(ncalls)
rc=0
pg_ok=$(RAILWAY_WORKSPACE_ID=ws-backups "$pg_status" --project gitfacet-saas --environment staging 2>&1) || rc=$?
check "railway-pg-backup-status.sh: enabled backup exits 0 (rc=$rc)" test "$rc" = 0
check "railway-pg-backup-status.sh: prints volume name" grep -Fq 'volume: postgres-volume' <<<"$pg_ok"
check "railway-pg-backup-status.sh: prints DAILY schedule and cron" grep -Fq 'schedule: DAILY (42 22 * * *)' <<<"$pg_ok"
check "railway-pg-backup-status.sh: queries Projects, PostgresVolumes, VolumeBackupSchedule only" \
  test "$(since "$n" | jq -sc 'map({kind, operation})')" = '[{"kind":"query","operation":"Projects"},{"kind":"query","operation":"PostgresVolumes"},{"kind":"query","operation":"VolumeBackupSchedule"}]'
rc=0
pg_dis=$(RAILWAY_WORKSPACE_ID=ws-backups "$pg_status" --project gitfacet-saas-disabled --environment staging 2>&1) || rc=$?
check "railway-pg-backup-status.sh: disabled schedule exits 1 (rc=$rc)" test "$rc" = 1
check "railway-pg-backup-status.sh: disabled schedule explains fix" grep -Fq 'Automated Railway volume backups are not enabled' <<<"$pg_dis"
rc=0
pg_den=$(RAILWAY_API_TOKEN=canary-token-pg-status RAILWAY_WORKSPACE_ID=ws-backups "$pg_status" --project gitfacet-tfstate --environment production 2>&1) || rc=$?
check "railway-pg-backup-status.sh: unauthorized schedule read exits 1 (rc=$rc)" test "$rc" = 1
check "railway-pg-backup-status.sh: unauthorized read mentions permission/read error" grep -Fq 'Automated Railway volume backup status could not be read' <<<"$pg_den"
# shellcheck disable=SC2016
check "railway-pg-backup-status.sh: API error never prints token" bash -c '! grep -Fq canary-token-pg-status <<<"$1"' _ "$pg_den"
rc=0
pg_mid=$(RAILWAY_WORKSPACE_ID=ws-backups "$pg_status" --project gitfacet-saas-missing-id --environment staging 2>&1) || rc=$?
check "railway-pg-backup-status.sh: missing volume instance id exits 1 (rc=$rc)" test "$rc" = 1
# shellcheck disable=SC2016
check "railway-pg-backup-status.sh: missing instance id reports missing id, not unattached volume" \
  bash -c 'grep -Fq "missing volume instance ID" <<<"$1" && ! grep -Fq "No Postgres volume is attached" <<<"$1"' _ "$pg_mid"

fi

if [[ $dry_run_group == C ]]; then
# ---------------------------------------------------------------- 7. migrations
echo "== 7. Postgres migrations"
mig=$root/web/scripts/test-migrations.sh
if [[ ${DRY_RUN_SKIP_DOCKER:-0} == 1 ]]; then
  if [[ ${DRY_RUN_REQUIRE_DOCKER:-0} == 1 ]]; then
    ko "migrations: Docker is required but DRY_RUN_SKIP_DOCKER=1"
  else
    echo "SKIP   migrations (DRY_RUN_SKIP_DOCKER=1)"
  fi
elif [[ ! -f $mig ]]; then
  if [[ ${DRY_RUN_REQUIRE_DOCKER:-0} == 1 ]]; then
    ko "migrations: web/scripts/test-migrations.sh is missing"
  else
    echo "SKIP   migrations: delegated to web/scripts/test-migrations.sh (web package), absent from this copy"
  fi
else
  check "web/scripts/test-migrations.sh" bash "$mig"
fi
echo "== 7b. Postgres backup & restore drill"
pg_drill=$root/infra/tests/test-pg-backup-restore.sh
if [[ ${DRY_RUN_SKIP_DOCKER:-0} == 1 ]]; then
  if [[ ${DRY_RUN_REQUIRE_DOCKER:-0} == 1 ]]; then
    ko "pg-backup-restore: Docker is required but DRY_RUN_SKIP_DOCKER=1"
  else
    echo "SKIP   pg-backup-restore (DRY_RUN_SKIP_DOCKER=1)"
  fi
elif [[ ! -f $pg_drill ]]; then
  ko "pg-backup-restore: infra/tests/test-pg-backup-restore.sh is missing"
else
  check "infra/tests/test-pg-backup-restore.sh" bash "$pg_drill"
fi
fi

echo
echo "dry-run: $passed OK, $failed FAIL"
if ((failed > 0)); then
  echo "--- tofu log (tail) ---"
  tail -n 60 "$work/tofu.log" 2>/dev/null || true
  exit 1
fi
