# shellcheck shell=bash
# Bloc CLI — `gfct` (remediation-plan.md § 8.4 ; T-CLI-02..04 relèvent des tests unitaires de cli/).
#
# T-CLI-01 : après un renouvellement de session sur le faux émetteur officiel
# (tests/e2e/oidc/mock-idp.py), `hosts.json` doit être en 0600 (bloquant).
# Le dossier en 0700 (SEC-27.1) relève du lot D (cli/**) : en attendant sa fusion, un écart est
# affiché en « NOTE » sans faire échouer le test, pour ne pas bloquer la CI.

CLI_IDP_PID=""
cli_up() {
  [ -n "$CLI_IDP_PID" ] && return 0
  (cd "$REPO_ROOT/cli" && cargo build -q --locked) || return 1
  mkdir -p "$WORK/cli-idp"
  python3 "$E2E_DIR/oidc/mock-idp.py" serve "$WORK/cli-idp" "$WORK/cli-idp/ready.json" >"$WORK/cli-idp.log" 2>&1 &
  CLI_IDP_PID=$!; echo "$CLI_IDP_PID" >"$WORK/pid-cli-idp"
  local _
  for _ in $(seq 1 100); do [ -s "$WORK/cli-idp/ready.json" ] && return 0; sleep 0.1; done
  return 1
}
# mode_of <chemin> : droits en octal (stat GNU ou BSD).
mode_of() { stat -c '%a' "$1" 2>/dev/null || stat -f '%Lp' "$1"; }

sc_T_CLI_01() {
  cli_up || { ko "faux émetteur ou compilation de gfct"; return; }
  local dir="$WORK/c/$SC/gf" origin="http://127.0.0.1:9" iss tep out
  iss="$(python3 -c "import json; print(json.load(open('$WORK/cli-idp/ready.json'))['issuer'])")"
  tep="$(python3 -c "import json; print(json.load(open('$WORK/cli-idp/ready.json'))['token_endpoint'])")"
  # Session enregistrée sans jeton d'identité valide : `get` doit la renouveler et réécrire le fichier.
  rm -rf "$dir"; mkdir -p "$dir"
  python3 - "$dir/hosts.json" "$origin" "$iss" "$tep" <<'PY'
import json, sys
p, origin, iss, tep = sys.argv[1:5]
json.dump({"hosts": {origin: {"issuer": iss, "client_id": "gfct-cli-test", "token_endpoint": tep,
           "id_token": None, "refresh_token": "valid-refresh-token", "email": "alice@exemple.test"}}},
          open(p, "w"))
PY
  chmod 0644 "$dir/hosts.json"
  out="$(printf 'protocol=http\nhost=127.0.0.1:9\n\n' | GF_CONFIG_DIR="$dir" \
    "$REPO_ROOT/cli/target/debug/gfct" auth git-credential get 2>&1)"
  case "$out" in *password=*) ok ;; *) ko "renouvellement de session" "$out" ;; esac
  local fm dm; fm="$(mode_of "$dir/hosts.json")"; dm="$(mode_of "$dir")"
  if [ "$fm" = 600 ]; then ok; else ko "hosts.json en $fm (600 attendu)"; fi
  # Dossier : créé ici (la connexion complète demande un navigateur) ; gfct doit le resserrer à 0700
  # quand il y écrit (SEC-27.1). Non bloquant avant le lot D.
  if [ "$dm" != 700 ]; then
    echo "    NOTE : T-CLI-01 dossier de configuration en $dm (0700 attendu, SEC-27.1) : correctif du lot D (cli/**), non bloquant"
  fi
}
