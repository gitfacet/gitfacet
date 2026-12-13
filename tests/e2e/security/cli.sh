# shellcheck shell=bash
# CLI block — `gfct` (remediation-plan.md § 8.4; T-CLI-02..04 are unit tests in cli/).
#
# T-CLI-01: after refreshing a session against the mock issuer (tests/e2e/oidc/mock-idp.py),
# the config directory must be 0700 and `hosts.json` must be 0600 (SEC-27.1).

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

sc_T_CLI_01() {
  cli_up || { ko "mock issuer or gfct build"; return; }
  local dir="$WORK/c/$SC/gf" origin="http://127.0.0.1:9" iss tep out
  iss="$(python3 -c "import json; print(json.load(open('$WORK/cli-idp/ready.json'))['issuer'])")"
  tep="$(python3 -c "import json; print(json.load(open('$WORK/cli-idp/ready.json'))['token_endpoint'])")"
  # Saved session without a valid id_token: `get` must refresh and rewrite the file.
  rm -rf "$dir"; mkdir -p "$dir"
  python3 - "$dir/hosts.json" "$origin" "$iss" "$tep" <<'PY'
import json, sys
p, origin, iss, tep = sys.argv[1:5]
json.dump({"hosts": {origin: {"active": "alice@example.test", "profiles": {"alice@example.test": {
           "issuer": iss, "client_id": "gfct-cli-test", "token_endpoint": tep,
           "id_token": None, "refresh_token": "valid-refresh-token", "email": "alice@example.test"}}}}},
          open(p, "w"))
PY
  chmod 0644 "$dir/hosts.json"
  out="$(printf 'protocol=http\nhost=127.0.0.1:9\n\n' | GF_CONFIG_DIR="$dir" \
    "$REPO_ROOT/cli/target/debug/gfct" auth git-credential get 2>&1)"
  case "$out" in *password=*) ok ;; *) ko "session refresh" "$out" ;; esac
  local fm dm; fm="$(mode_of "$dir/hosts.json")"; dm="$(mode_of "$dir")"
  if [ "$fm" = 600 ]; then ok; else ko "hosts.json mode is $fm (expected 600)"; fi
  if [ "$dm" = 700 ]; then ok; else ko "config directory mode is $dm (expected 0700, SEC-27.1)"; fi
}
