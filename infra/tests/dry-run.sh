#!/usr/bin/env bash
# Essai à blanc de l'infrastructure : exécute pour de vrai les scripts et le module dns contre
# les faux services de mock-apis.py, sans aucun secret ni accès aux vrais comptes.
#
# Dépendances : python3, jq, curl, tofu (ou TOFU=<chemin>).
# Étapes 1 à 6 : voir docs/design/opus-infra-package.md §9.
# Étape 8 : validité des racines (dont envs/site) et domaines par défaut (D1).
# Étape 9 : tests/e2e/smoke-site.sh contre une fausse landing Python locale (cas passant et refus).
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
site_domain_is_www() {
  grep -Eq '^[[:space:]]*default[[:space:]]*=[[:space:]]*"www\.gitfacet\.com"' "$root/infra/envs/site/variables.tf"
}
check "site : site_domain par défaut = www.gitfacet.com" site_domain_is_www

# ---------------------------------------------------------------- 9. smoke-site.sh hors ligne
echo "== 9. tests/e2e/smoke-site.sh contre une fausse landing locale"
cat >"$work/fake-site.py" <<'PY'
# Fausse landing : <mode> <fichier de port>. Modes : ok, asset404, nocsp.
import http.server, os, sys

MODE, PORT_FILE = sys.argv[1], sys.argv[2]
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

    def do_GET(self):
        if self.path == "/healthz":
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
smoke_site() { # <mode> : lance la fausse landing, puis smoke-site.sh contre elle ; rend son code
  local mode=$1 port_file=$work/fake-site-$1.port pid port rc=0
  python3 -I "$work/fake-site.py" "$mode" "$port_file" &
  pid=$!
  for _ in $(seq 1 50); do [[ -s $port_file ]] && break; sleep 0.1; done
  port=$(cat "$port_file" 2>/dev/null || true)
  if [[ -z $port ]]; then
    kill "$pid" 2>/dev/null || true
    return 99
  fi
  SMOKE_RETRIES=3 SMOKE_SLEEP=0 bash "$root/tests/e2e/smoke-site.sh" "http://127.0.0.1:$port" \
    >"$work/smoke-site-$mode.log" 2>&1 || rc=$?
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  return "$rc"
}
check "smoke-site.sh : fausse landing conforme acceptée" smoke_site ok
rc=0
smoke_site asset404 || rc=$?
check "smoke-site.sh : asset /_astro/ en 404 refusé, code 1 (rc=$rc)" test "$rc" = 1
check "smoke-site.sh : l'échec nomme l'asset" grep -q '/_astro/index.abc123.css : code 404' "$work/smoke-site-asset404.log"
rc=0
smoke_site nocsp || rc=$?
check "smoke-site.sh : CSP absente refusée, code 1 (rc=$rc)" test "$rc" = 1
check "smoke-site.sh : l'échec nomme la CSP" grep -q 'Content-Security-Policy absent' "$work/smoke-site-nocsp.log"

# ---------------------------------------------------------------- 10. CNAME parking GoDaddy sur www
echo "== 10. godaddy-clear-default-www.sh (CNAME par défaut GoDaddy sur www)"
gd_clear=$root/infra/scripts/godaddy-clear-default-www.sh
printf 'Authorization: Bearer dry-run\n' >"$work/gd-hdr"
chmod 600 "$work/gd-hdr"
gd_post_www() { # <zone> <data>
  curl -fsS -o /dev/null -X POST -H "@$work/gd-hdr" -H 'Content-Type: application/json' \
    --data "{\"name\":\"www\",\"type\":\"CNAME\",\"data\":\"$2\",\"ttl\":3600}" \
    "$GODADDY_API_URL/zones/$1/dns-records"
}
gd_www_count() { # <zone>
  curl -fsS -H "@$work/gd-hdr" -H 'Accept: application/json' \
    "$GODADDY_API_URL/zones/$1/dns-records?type=CNAME&name=www&pageSize=100" | jq '.items | length'
}
gd_post_www exemple.test '@'
n=$(ncalls)
rc=0
GODADDY_API_TOKEN=dry-run "$gd_clear" exemple.test >"$work/gd-clear-at.log" 2>&1 || rc=$?
check "www -> @ : code 0 (rc=$rc)" test "$rc" = 0
check "www -> @ : un DELETE envoyé" test "$(count_since "$n" '.service == "godaddy" and .method == "DELETE"')" = 1
check "www -> @ : zone vidée" test "$(gd_www_count exemple.test)" = 0

gd_post_www exemple.test 'exemple.test.'
n=$(ncalls)
rc=0
GODADDY_API_TOKEN=dry-run "$gd_clear" exemple.test >"$work/gd-clear-dot.log" 2>&1 || rc=$?
check "www -> <zone>. : code 0 (rc=$rc)" test "$rc" = 0
check "www -> <zone>. : un DELETE envoyé" test "$(count_since "$n" '.service == "godaddy" and .method == "DELETE"')" = 1
check "www -> <zone>. : zone vidée" test "$(gd_www_count exemple.test)" = 0

gd_post_www exemple.test 'landing.up.railway.app'
n=$(ncalls)
rc=0
GODADDY_API_TOKEN=dry-run "$gd_clear" exemple.test >"$work/gd-clear-keep.log" 2>&1 || rc=$?
check "www -> Railway : code 0 (rc=$rc)" test "$rc" = 0
check "www -> Railway : aucun DELETE" test "$(count_since "$n" '.service == "godaddy" and .method == "DELETE"')" = 0
check "www -> Railway : toujours présent" test "$(gd_www_count exemple.test)" = 1

n=$(ncalls)
rc=0
GODADDY_API_TOKEN=dry-run "$gd_clear" vide.test >"$work/gd-clear-empty.log" 2>&1 || rc=$?
check "zone sans www : code 0 (rc=$rc)" test "$rc" = 0
check "zone sans www : aucun DELETE" test "$(count_since "$n" '.service == "godaddy" and .method == "DELETE"')" = 0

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
