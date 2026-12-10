#!/usr/bin/env bash
# Essai à blanc de l'infrastructure : exécute pour de vrai les scripts et le module dns contre
# les faux services de mock-apis.py, sans aucun secret ni accès aux vrais comptes.
#
# Dépendances : python3, jq, curl, tofu (ou TOFU=<chemin>).
# Étapes 1 à 6 : voir docs/design/opus-infra-package.md §9.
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

python3 "$root/infra/tests/mock-apis.py" serve "$work/mock" "$work/ready.json" &
mock_pid=$!
for _ in $(seq 1 50); do [[ -s $work/ready.json ]] && break; sleep 0.1; done
[[ -s $work/ready.json ]] || { echo "dry-run : les faux services n'ont pas démarré" >&2; exit 2; }
calls=$work/mock/calls.jsonl

export RAILWAY_API_TOKEN=dry-run RAILWAY_WORKSPACE_ID=ws-dry-run
RAILWAY_GRAPHQL_ENDPOINT=$(jq -r .railway "$work/ready.json")
GODADDY_API_URL=$(jq -r .godaddy "$work/ready.json")
CLERK_API_URL=$(jq -r .clerk "$work/ready.json")
export RAILWAY_GRAPHQL_ENDPOINT GODADDY_API_URL CLERK_API_URL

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
echo "== 6. module dns contre le faux GoDaddy"
fx=$work/dns-fixture
mkdir -p "$fx"
sed "s#\"../../modules/dns\"#\"$root/infra/modules/dns\"#" "$root/infra/tests/dns-fixture/main.tf" >"$fx/main.tf"
cp "$root/infra/tests/dns-fixture/.terraform.lock.hcl" "$fx/"
export TF_VAR_godaddy_uri=$GODADDY_API_URL
tf() { "$tofu_bin" -chdir="$fx" "$@" -no-color >>"$work/tofu.log" 2>&1; }
records() { # <valeur TXT> -> fichier de variables
  jq -n --arg txt "$1" '{records: {
    "app-route":  {name: "app", type: "CNAME", data: "abc123.up.railway.app"},
    "app-verify": {name: "_railway-verify.app", type: "TXT", data: $txt}
  }}' >"$fx/records.tfvars.json"
}
records "railway-verify=v1"
check "tofu init" tf init -input=false
n=$(ncalls)
check "tofu apply" tf apply -auto-approve -var-file=records.tfvars.json
check "deux enregistrements créés (POST)" test "$(count_since "$n" '.service == "godaddy" and .method == "POST"')" = 2
rc=0
tf plan -detailed-exitcode -var-file=records.tfvars.json || rc=$?
check "plan sans changement : code 0 (rc=$rc)" test "$rc" = 0
records "railway-verify=v2"
n=$(ncalls)
check "tofu apply après changement de valeur" tf apply -auto-approve -var-file=records.tfvars.json
check "changement de valeur : un PUT" test "$(count_since "$n" '.service == "godaddy" and .method == "PUT"')" = 1
n=$(ncalls)
check "tofu destroy" tf destroy -auto-approve -var-file=records.tfvars.json
check "destruction : deux DELETE" test "$(count_since "$n" '.service == "godaddy" and .method == "DELETE"')" = 2

check "espace de travail vide pour les refus" tf workspace new refus
jq -n '{records: {root: {name: "@", type: "CNAME", data: "abc.up.railway.app"}}}' >"$fx/cname-root.tfvars.json"
jq -n '{records: {short: {name: "x", type: "TXT", data: "y", ttl: 300}}}' >"$fx/ttl-300.tfvars.json"
for bad in cname-root ttl-300; do
  n=$(ncalls)
  rc=0
  tf plan -var-file="$bad.tfvars.json" || rc=$?
  check "$bad : plan refusé (rc=$rc)" test "$rc" != 0
  check "$bad : aucun appel à GoDaddy" test "$(ncalls)" = "$n"
done
check "message D1 affiché" grep -q 'GoDaddy v3 refuse un CNAME à la racine' "$work/tofu.log"

curl -fsS -o /dev/null -X POST -H 'Authorization: Bearer dry-run' -H 'Content-Type: application/json' \
  --data '{"name":"@","type":"A","data":"203.0.113.10","ttl":600}' "$GODADDY_API_URL/zones/dryrun.test/dns-records"
rc=0
GODADDY_API_TOKEN=dry-run "$root/infra/scripts/godaddy-dns-audit.sh" dryrun.test >"$work/audit.log" 2>&1 || rc=$?
check "audit : A préexistant sur @ signalé, code 2 (rc=$rc)" test "$rc" = 2
check "audit : commande tofu import proposée" grep -q 'tofu import' "$work/audit.log"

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
