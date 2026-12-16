# shellcheck shell=bash
# JWT block — forged tokens (`oidc` gateway, instrumented mock issuer security/idp.py).

IDP_WORK="$WORK/idp"; IDP_PID=""; ISS=""; IDP_CA=""; JWT_GW=""
# jwt_up: mock issuer and `oidc` gateway (ORG_DOMAIN=example.test), started once.
jwt_up() {
  [ -n "$JWT_GW" ] && return 0
  mkdir -p "$IDP_WORK"
  python3 "$SEC_DIR/idp.py" serve "$IDP_WORK" "$IDP_WORK/ready.json" >"$WORK/idp.log" 2>&1 &
  # shellcheck disable=SC2034 # stopped by security_down (run-security.sh)
  IDP_PID=$!
  wait_mock_idp "$IDP_WORK/ready.json" "$IDP_PID" "$WORK/idp.log" || {
    kill "$IDP_PID" 2>/dev/null; IDP_PID=""; return 1
  }
  ISS="$(python3 -c "import json; print(json.load(open('$IDP_WORK/ready.json'))['issuer'])")"
  IDP_CA="$(python3 -c "import json; print(json.load(open('$IDP_WORK/ready.json'))['ca_cert'])")"
  jwt_gateway jwt || return 1
  JWT_GW="http://127.0.0.1:$(cat "$WORK/port-jwt")"
}
# jwt_gateway <name> [VAR=value...]: oidc gateway in front of the mock issuer.
jwt_gateway() {
  local name="$1"; shift
  sec_gateway "$name" IDENTITY_PROVIDER=oidc OIDC_ISSUER="$ISS" OIDC_CLI_CLIENT_ID=gfct-cli-test \
    OIDC_CLI_CLIENT_SECRET="$MARK_CLI" ORG_DOMAIN=example.test \
    PUBLIC_URL=https://gateway.example.test SSL_CERT_FILE="$IDP_CA" "$@"
}
claims() { # claims [key=json_value...]: modified baseline token (value "-": key removed)
  python3 - "$ISS" "$@" <<'PY'
import json, re, sys, time
now = int(time.time())
c = {"iss": sys.argv[1], "aud": "gfct-cli-test", "sub": "user_alice", "email": "alice@example.test",
     "email_verified": True, "iat": now, "exp": now + 600}
for kv in sys.argv[2:]:
    k, v = kv.split("=", 1)
    if v == "-":
        c.pop(k, None)
    else:
        v = v.replace("NOW", str(now))
        m = re.fullmatch(r"(-?\d+)([+-]\d+)", v)
        c[k] = int(m.group(1)) + int(m.group(2)) if m else json.loads(v)
print(json.dumps(c))
PY
}
sign() { python3 "$SEC_DIR/idp.py" sign "$IDP_WORK" "$@"; }
# jwt_401 <label> <token> [accepted codes...]: 401 + Basic WWW-Authenticate by default.
jwt_401() {
  local label="$1" tok="$2"; shift 2
  GW_BASE="$JWT_GW" oidc_code "$tok" >/dev/null
  if [ $# -gt 0 ]; then expect_code "$label" "$@"; return; fi
  expect_code "$label" 401
  if [ "$CODE" = 401 ]; then
    case "$(hdr www-authenticate)" in Basic*) ok ;; *) ko "$label: missing WWW-Authenticate" ;; esac
  fi
}
jwks_calls() { grep -c 'jwks.json' "$IDP_WORK/requests.log" 2>/dev/null || echo 0; }

sc_T_JWT_00() { jwt_up || { ko "oidc gateway"; return; }; jwt_401 "baseline token" "$(sign "$(claims)")" 200; }
sc_T_JWT_01() {
  jwt_up || return; local a
  for a in none None NONE nOnE; do jwt_401 "alg $a" "$(forge_jwt "$a" k1 "$(claims)")"; done
}
sc_T_JWT_02() { jwt_up || return; jwt_401 "HS256 public key" "$(forge_jwt HS256 k1 "$(claims)" "$IDP_WORK/public.pem")"; }
sc_T_JWT_03() {
  jwt_up || return
  openssl genrsa -out "$WORK/other.pem" 2048 2>/dev/null
  jwt_401 "other key, same kid" "$(sign "$(claims)" k1 "$WORK/other.pem")"
}
sc_T_JWT_04() {
  jwt_up || return; local k long
  jwt_401 "missing kid" "$(forge_jwt 'RAW:{"alg":"RS256","typ":"JWT"}' - "$(claims)")"
  long="$(printf 'k%.0s' $(seq 1 10000))"
  for k in unknown ../../etc/passwd $'k1\r\nINJECTED' "$long"; do
    jwt_401 "kid ${k:0:20}" "$(sign "$(claims)" "$k")" 401 503
  done
  if grep -a -q '^INJECTED' "$WORK/gateway-jwt.log"; then ko "kid: injected log line"; else ok; fi
}
sc_T_JWT_05() {
  jwt_up || return; local h
  for h in "{\"alg\":\"RS256\",\"kid\":\"k1\",\"jku\":\"$ISS/jku-canary\"}" \
    "{\"alg\":\"RS256\",\"kid\":\"zz\",\"x5u\":\"$ISS/x5u-canary\"}" \
    '{"alg":"RS256","kid":"zz","jwk":{"kty":"RSA","n":"AQAB","e":"AQAB"}}'; do
    jwt_401 "header ${h:0:40}" "$(forge_jwt "RAW:$h" - "$(claims)")" 401 503
  done
  if grep -q -E 'jku-canary|x5u-canary' "$IDP_WORK/requests.log"; then ko "jku/x5u address called"; else ok; fi
}
sc_T_JWT_06() {
  jwt_up || return; local v
  for v in "exp=NOW-180" "exp=-" 'exp="tomorrow"' "exp=9223372036854775807"; do
    jwt_401 "$v" "$(sign "$(claims "$v")")"
  done
}
sc_T_JWT_07() { jwt_up || return; jwt_401 "future nbf" "$(sign "$(claims "nbf=NOW+3600")")"; }
sc_T_JWT_08() {
  jwt_up || return
  jwt_401 "future iat" "$(sign "$(claims "iat=NOW+3600" "exp=NOW+4000")")"
  jwt_401 "3601s lifetime" "$(sign "$(claims "iat=NOW" "exp=NOW+3601")")"
}
sc_T_JWT_09() {
  jwt_up || return
  jwt_401 "other iss" "$(sign "$(claims 'iss="https://other.example"')")"
  jwt_401 "other aud" "$(sign "$(claims 'aud="other"')")"
  jwt_401 "aud list" "$(sign "$(claims 'aud=["gfct-cli-test","other"]')")"
}
sc_T_JWT_10() {
  jwt_up || return
  jwt_401 "unverified email" "$(sign "$(claims email_verified=false)")"
  jwt_401 "missing email" "$(sign "$(claims email=-)")"
  jwt_401 "out-of-domain email" "$(sign "$(claims 'email="alice@other.test"')")"
}
sc_T_JWT_11() {
  jwt_up || return
  sec_gateway j11 IDENTITY_PROVIDER=oidc OIDC_ISSUER="$ISS" OIDC_CLI_CLIENT_ID=gfct-cli-test \
    OIDC_CLI_CLIENT_SECRET="$MARK_CLI" PUBLIC_URL=https://gateway.example.test SSL_CERT_FILE="$IDP_CA" || return
  local base="http://127.0.0.1:$(cat "$WORK/port-j11")"
  GW_BASE="$base" oidc_code "$(sign "$(claims 'email="alice@external.example"')")" >/dev/null
  expect_code "declared user remains authorized" 200
  GW_BASE="$base" oidc_code "$(sign "$(claims 'sub="user_stranger"' 'email="stranger@other.test"')")" >/dev/null
  expect_code "unlisted user is denied" 403
  sec_stop j11
}
sc_T_JWT_12() {
  jwt_up || return; local before
  sleep 31 # wait out cooldown between two reloads left by previous tests
  before="$(jwks_calls)"
  # 200 RS256 tokens with unknown kids, prepared in one batch (curl config format).
  claims | python3 -c '
import base64, json, sys
b = lambda x: base64.urlsafe_b64encode(x).rstrip(b"=").decode()
url, c = sys.argv[1], sys.stdin.read().strip()
out = []
for i in range(1, 201):
    tok = b(json.dumps({"alg": "RS256", "kid": "k-%d" % i}).encode()) + "." + b(c.encode()) + ".c2ln"
    basic = base64.b64encode(("x:" + tok).encode()).decode()
    out.append("url = \"%s\"\noutput = \"/dev/null\"\nheader = \"Authorization: Basic %s\"\n" % (url, basic))
print("next\n".join(out), end="")
' "$JWT_GW/private/depot.git/info/refs?service=git-upload-pack" >"$WORK/kids.curl"
  # 25 parallel requests in a single curl process (does not wait on other harness processes).
  curl -s --parallel --parallel-max 25 -K "$WORK/kids.curl"
  local sent; sent="$(grep -c '^url' "$WORK/kids.curl")"
  [ "$sent" = 200 ] || ko "burst: $sent requests prepared"
  local n=$(( $(jwks_calls) - before ))
  if [ "$n" -le 2 ]; then ok; else ko "$n JWKS calls for 200 unknown kids (expected <= 2)"; fi
  jwt_401 "valid token after burst" "$(sign "$(claims)")" 200
}
sc_T_JWT_13() {
  jwt_up || return; local pid t0 dt rss0 rss1 port
  printf big >"$IDP_WORK/mode"
  SEC_WAIT=healthz jwt_gateway j13 || { ko "j13 gateway"; printf normal >"$IDP_WORK/mode"; return; }
  port="$(cat "$WORK/port-j13")"; pid="$(cat "$WORK/pid-j13")"
  rss0="$(gw_rss "$pid")"
  t0="$(now_ms)"
  GW_BASE="http://127.0.0.1:$port" oidc_code "$(sign "$(claims)")" >/dev/null
  dt=$(( $(now_ms) - t0 ))
  expect_code "5 MiB JWKS" 503 401
  if [ "$dt" -lt 10000 ]; then ok; else ko "5 MiB JWKS: response in $dt ms"; fi
  printf hang >"$IDP_WORK/mode"
  t0="$(now_ms)"
  GW_BASE="http://127.0.0.1:$port" oidc_code "$(sign "$(claims)" k-hung)" >/dev/null
  dt=$(( $(now_ms) - t0 ))
  expect_code "hung issuer" 503 401
  if [ "$dt" -lt 10000 ]; then ok; else ko "hung issuer: response in $dt ms"; fi
  printf normal >"$IDP_WORK/mode"
  rss1="$(gw_rss "$pid")"
  if [ $(( ${rss1:-0} - ${rss0:-0} )) -lt 65536 ]; then ok; else ko "memory: $rss0 -> $rss1 KiB"; fi
  sec_stop j13
}
sc_T_JWT_14() {
  jwt_up || return; local tok; tok="$(sign "$(claims)")"
  local dir="$WORK/c/$SC/etienne"; rm -rf "$dir"
  git -c credential.helper= -c "http.extraHeader=Authorization: Basic $(printf 'etienne:%s' "$tok" | base64 | tr -d '\r\n')" \
    clone -q "$JWT_GW/private/depot.git" "$dir" >"$WORK/jwt14.out" 2>&1
  # Expected view: alice's (token subject), read via the dev gateway.
  clone alice a
  local want got; want="$(files a)"; got="$(git -C "$dir" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//')"
  if [ -n "$want" ] && [ "$got" = "$want" ]; then ok
  else ko "Basic username not ignored (view differs from alice's)" "$(cat "$WORK/jwt14.out")"; fi
}
sc_T_JWT_15() {
  jwt_up || return; local t big
  t="$(sign "$(claims)")"
  big="$(head -c 1048576 /dev/zero | tr '\0' A)"
  for v in "${t:0:40}" "aaa.bbb" "a.b.c.d" "%%%.***.@@@"; do
    GW_BASE="$JWT_GW" oidc_code "$v" >/dev/null
    case "$CODE" in 400|401|431|413) ok ;; *) ko "malformed token ${v:0:20}: code $CODE" ;; esac
  done
  # 1 MiB token: too long for a command line, header read from a file.
  printf 'Authorization: Basic %s\n' "$(printf 'x:%s' "$big" | base64 | tr -d '\r\n')" >"$WORK/big.h"
  CODE="$(raw_http_header_file "$JWT_GW/private/depot.git/info/refs?service=git-upload-pack" "$WORK/big.h")"
  # 000: hyper closes the connection as soon as the header exceeds its buffer (~400 KiB), before curl
  # finishes writing; the refusal is then the connection close itself.
  case "$CODE" in 000|400|401|431|413) ok ;; *) ko "1 MiB token: code $CODE" ;; esac
  CODE="$(curl -s -o /dev/null -w '%{http_code}' "$JWT_GW/healthz")"
  if [ "$CODE" = 200 ]; then ok; else ko "gateway dead after 1 MiB token"; fi
}
sc_T_DEV_01() {
  local port; port="$(free_port)"
  env -i PATH="$PATH" HOME="$HOME" IDENTITY_PROVIDER=dev GITACL_LISTEN="0.0.0.0:$port" \
    GITACL_CACHE_DIR=/tmp/git-acl GITACL_STATE_DIR="$WORK/state-dev01" GITACL_UPSTREAM_URL="http://127.0.0.1:$(upstream_port)" GITACL_REPO=private/depot \
    timeout 20 "$GW_BIN" >"$WORK/gateway-dev01.log" 2>&1
  local rc=$?
  if [ "$rc" -ne 0 ] && [ "$rc" -ne 124 ]; then ok; else ko "dev on 0.0.0.0 started (rc=$rc)"; fi
  if grep -q "GITACL_DEV_ALLOW_REMOTE" "$WORK/gateway-dev01.log"; then ok; else ko "missing explicit message"; fi
}
