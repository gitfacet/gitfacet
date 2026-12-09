# shellcheck shell=bash
# Bloc JWT — jetons forgés (passerelle `oidc`, faux émetteur instrumenté security/idp.py).

IDP_WORK="$WORK/idp"; IDP_PID=""; ISS=""; IDP_CA=""; JWT_GW=""
# jwt_up : faux émetteur et passerelle `oidc` (ORG_DOMAIN=exemple.test), une seule fois.
jwt_up() {
  [ -n "$JWT_GW" ] && return 0
  mkdir -p "$IDP_WORK"
  python3 "$SEC_DIR/idp.py" serve "$IDP_WORK" "$IDP_WORK/ready.json" >"$WORK/idp.log" 2>&1 &
  # shellcheck disable=SC2034 # arrêté par security_down (run-security.sh)
  IDP_PID=$!
  local _
  for _ in $(seq 1 100); do [ -s "$IDP_WORK/ready.json" ] && break; sleep 0.1; done
  ISS="$(python3 -c "import json; print(json.load(open('$IDP_WORK/ready.json'))['issuer'])")"
  IDP_CA="$(python3 -c "import json; print(json.load(open('$IDP_WORK/ready.json'))['ca_cert'])")"
  jwt_gateway jwt || return 1
  JWT_GW="http://127.0.0.1:$(cat "$WORK/port-jwt")"
}
# jwt_gateway <nom> [VAR=valeur…] : passerelle oidc devant le faux émetteur.
jwt_gateway() {
  local name="$1"; shift
  sec_gateway "$name" IDENTITY_PROVIDER=oidc OIDC_ISSUER="$ISS" OIDC_CLI_CLIENT_ID=gfct-cli-test \
    OIDC_CLI_CLIENT_SECRET="$MARK_CLI" ORG_DOMAIN=exemple.test \
    PUBLIC_URL=https://passerelle.exemple.test SSL_CERT_FILE="$IDP_CA" "$@"
}
claims() { # claims [clé=valeur json…] : jeton de référence modifié (valeur « - » : clé retirée)
  python3 - "$ISS" "$@" <<'PY'
import json, re, sys, time
now = int(time.time())
c = {"iss": sys.argv[1], "aud": "gfct-cli-test", "sub": "user_alice", "email": "alice@exemple.test",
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
# jwt_401 <libellé> <jeton> [codes admis…] : 401 + WWW-Authenticate Basic par défaut.
jwt_401() {
  local label="$1" tok="$2"; shift 2
  GW_BASE="$JWT_GW" oidc_code "$tok" >/dev/null
  if [ $# -gt 0 ]; then expect_code "$label" "$@"; return; fi
  expect_code "$label" 401
  if [ "$CODE" = 401 ]; then
    case "$(hdr www-authenticate)" in Basic*) ok ;; *) ko "$label : WWW-Authenticate absent" ;; esac
  fi
}
jwks_calls() { grep -c 'jwks.json' "$IDP_WORK/requests.log" 2>/dev/null || echo 0; }

sc_T_JWT_00() { jwt_up || { ko "passerelle oidc"; return; }; jwt_401 "jeton de référence" "$(sign "$(claims)")" 200; }
sc_T_JWT_01() {
  jwt_up || return; local a
  for a in none None NONE nOnE; do jwt_401 "alg $a" "$(forge_jwt "$a" k1 "$(claims)")"; done
}
sc_T_JWT_02() { jwt_up || return; jwt_401 "HS256 clé publique" "$(forge_jwt HS256 k1 "$(claims)" "$IDP_WORK/public.pem")"; }
sc_T_JWT_03() {
  jwt_up || return
  openssl genrsa -out "$WORK/autre.pem" 2048 2>/dev/null
  jwt_401 "autre clé, même kid" "$(sign "$(claims)" k1 "$WORK/autre.pem")"
}
sc_T_JWT_04() {
  jwt_up || return; local k long
  jwt_401 "kid absent" "$(forge_jwt 'RAW:{"alg":"RS256","typ":"JWT"}' - "$(claims)")"
  long="$(printf 'k%.0s' $(seq 1 10000))"
  for k in inconnu ../../etc/passwd $'k1\r\nINJECTE' "$long"; do
    jwt_401 "kid ${k:0:20}" "$(sign "$(claims)" "$k")" 401 503
  done
  if grep -a -q '^INJECTE' "$WORK/gateway-jwt.log"; then ko "kid : ligne de journal injectée"; else ok; fi
}
sc_T_JWT_05() {
  jwt_up || return; local h
  for h in "{\"alg\":\"RS256\",\"kid\":\"k1\",\"jku\":\"$ISS/jku-temoin\"}" \
    "{\"alg\":\"RS256\",\"kid\":\"zz\",\"x5u\":\"$ISS/x5u-temoin\"}" \
    '{"alg":"RS256","kid":"zz","jwk":{"kty":"RSA","n":"AQAB","e":"AQAB"}}'; do
    jwt_401 "en-tête ${h:0:40}" "$(forge_jwt "RAW:$h" - "$(claims)")" 401 503
  done
  if grep -q -E 'jku-temoin|x5u-temoin' "$IDP_WORK/requests.log"; then ko "adresse jku/x5u appelée"; else ok; fi
}
sc_T_JWT_06() {
  jwt_up || return; local v
  for v in "exp=NOW-180" "exp=-" 'exp="demain"' "exp=9223372036854775807"; do
    jwt_401 "$v" "$(sign "$(claims "$v")")"
  done
}
sc_T_JWT_07() { jwt_up || return; jwt_401 "nbf futur" "$(sign "$(claims "nbf=NOW+3600")")"; }
sc_T_JWT_08() {
  jwt_up || return
  jwt_401 "iat futur" "$(sign "$(claims "iat=NOW+3600" "exp=NOW+4000")")"
  jwt_401 "durée 3601 s" "$(sign "$(claims "iat=NOW" "exp=NOW+3601")")"
}
sc_T_JWT_09() {
  jwt_up || return
  jwt_401 "iss autre" "$(sign "$(claims 'iss="https://autre.example"')")"
  jwt_401 "aud autre" "$(sign "$(claims 'aud="autre"')")"
  jwt_401 "aud liste" "$(sign "$(claims 'aud=["gfct-cli-test","autre"]')")"
}
sc_T_JWT_10() {
  jwt_up || return
  jwt_401 "email non vérifié" "$(sign "$(claims email_verified=false)")"
  jwt_401 "email absent" "$(sign "$(claims email=-)")"
  jwt_401 "email hors domaine" "$(sign "$(claims 'email="alice@autre.test"')")"
}
sc_T_JWT_11() {
  jwt_up || return
  local port; port="$(free_port)"
  env -i PATH="$PATH" HOME="$HOME" IDENTITY_PROVIDER=oidc OIDC_ISSUER="$ISS" \
    OIDC_CLI_CLIENT_ID=gfct-cli-test PUBLIC_URL=https://p.exemple.test SSL_CERT_FILE="$IDP_CA" \
    GITACL_LISTEN="127.0.0.1:$port" GITACL_JOSH_URL="$JOSH" GITACL_REPO=private/depot \
    GITACL_STATE_DIR="$WORK/state-j11" timeout 20 "$GW_BIN" >"$WORK/gateway-j11.log" 2>&1
  local rc=$?
  if [ "$rc" -ne 0 ] && [ "$rc" -ne 124 ]; then ok; else ko "démarrage sans ORG_DOMAIN ni OIDC_ORG_ID (rc=$rc)"; fi
  if grep -q "ORG_DOMAIN ou OIDC_ORG_ID" "$WORK/gateway-j11.log"; then ok; else ko "message explicite absent" "$(tail -3 "$WORK/gateway-j11.log")"; fi
}
sc_T_JWT_12() {
  jwt_up || return; local before
  sleep 31 # fin du délai entre deux rechargements laissé par les tests précédents
  before="$(jwks_calls)"
  # 200 jetons RS256 de kid inconnus, préparés en une fois (format de configuration de curl).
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
  # 25 requêtes en parallèle, un seul processus curl (n'attend pas les autres processus du banc).
  curl -s --parallel --parallel-max 25 -K "$WORK/kids.curl"
  local sent; sent="$(grep -c '^url' "$WORK/kids.curl")"
  [ "$sent" = 200 ] || ko "rafale : $sent requêtes préparées"
  local n=$(( $(jwks_calls) - before ))
  if [ "$n" -le 2 ]; then ok; else ko "$n appels JWKS pour 200 kid inconnus (≤ 2 attendus)"; fi
  jwt_401 "jeton valide après la rafale" "$(sign "$(claims)")" 200
}
sc_T_JWT_13() {
  jwt_up || return; local pid t0 dt rss0 rss1 port
  printf big >"$IDP_WORK/mode"
  SEC_WAIT=healthz jwt_gateway j13 || { ko "passerelle j13"; printf normal >"$IDP_WORK/mode"; return; }
  port="$(cat "$WORK/port-j13")"; pid="$(cat "$WORK/pid-j13")"
  rss0="$(gw_rss "$pid")"
  t0="$(now_ms)"
  GW_BASE="http://127.0.0.1:$port" oidc_code "$(sign "$(claims)")" >/dev/null
  dt=$(( $(now_ms) - t0 ))
  expect_code "JWKS de 5 Mio" 503 401
  if [ "$dt" -lt 10000 ]; then ok; else ko "JWKS de 5 Mio : réponse en $dt ms"; fi
  printf hang >"$IDP_WORK/mode"
  t0="$(now_ms)"
  GW_BASE="http://127.0.0.1:$port" oidc_code "$(sign "$(claims)" k-fige)" >/dev/null
  dt=$(( $(now_ms) - t0 ))
  expect_code "émetteur figé" 503 401
  if [ "$dt" -lt 10000 ]; then ok; else ko "émetteur figé : réponse en $dt ms"; fi
  printf normal >"$IDP_WORK/mode"
  rss1="$(gw_rss "$pid")"
  if [ $(( ${rss1:-0} - ${rss0:-0} )) -lt 65536 ]; then ok; else ko "mémoire : $rss0 → $rss1 Kio"; fi
  sec_stop j13
}
sc_T_JWT_14() {
  jwt_up || return; local tok; tok="$(sign "$(claims)")"
  local dir="$WORK/c/$SC/etienne"; rm -rf "$dir"
  git -c credential.helper= -c "http.extraHeader=Authorization: Basic $(printf 'etienne:%s' "$tok" | base64 | tr -d '\r\n')" \
    clone -q "$JWT_GW/private/depot.git" "$dir" >"$WORK/jwt14.out" 2>&1
  # Vue attendue : celle d'alice (sujet du jeton), lue par la passerelle dev.
  clone alice a
  local want got; want="$(files a)"; got="$(git -C "$dir" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//')"
  if [ -n "$want" ] && [ "$got" = "$want" ]; then ok
  else ko "nom d'utilisateur Basic non ignoré (vue autre que celle d'alice)" "$(cat "$WORK/jwt14.out")"; fi
}
sc_T_JWT_15() {
  jwt_up || return; local t big
  t="$(sign "$(claims)")"
  big="$(head -c 1048576 /dev/zero | tr '\0' A)"
  for v in "${t:0:40}" "aaa.bbb" "a.b.c.d" "%%%.***.@@@"; do
    GW_BASE="$JWT_GW" oidc_code "$v" >/dev/null
    case "$CODE" in 400|401|431|413) ok ;; *) ko "jeton malformé ${v:0:20} : code $CODE" ;; esac
  done
  # Jeton de 1 Mio : trop long pour une ligne de commande, en-tête lu depuis un fichier.
  printf 'Authorization: Basic %s\n' "$(printf 'x:%s' "$big" | base64 | tr -d '\r\n')" >"$WORK/big.h"
  CODE="$(curl -s -o /dev/null -w '%{http_code}' -H @"$WORK/big.h" \
    "$JWT_GW/private/depot.git/info/refs?service=git-upload-pack")"
  # 000 : hyper ferme la connexion dès que l'en-tête dépasse son tampon (≈ 400 Kio), avant que curl
  # ait fini d'écrire ; le refus est alors la fermeture elle-même.
  case "$CODE" in 000|400|401|431|413) ok ;; *) ko "jeton de 1 Mio : code $CODE" ;; esac
  CODE="$(curl -s -o /dev/null -w '%{http_code}' "$JWT_GW/healthz")"
  if [ "$CODE" = 200 ]; then ok; else ko "passerelle morte après le jeton de 1 Mio"; fi
}
sc_T_DEV_01() {
  local port; port="$(free_port)"
  env -i PATH="$PATH" HOME="$HOME" IDENTITY_PROVIDER=dev GITACL_LISTEN="0.0.0.0:$port" \
    GITACL_JOSH_URL="$JOSH" GITACL_REPO=private/depot GITACL_STATE_DIR="$WORK/state-dev01" \
    timeout 20 "$GW_BIN" >"$WORK/gateway-dev01.log" 2>&1
  local rc=$?
  if [ "$rc" -ne 0 ] && [ "$rc" -ne 124 ]; then ok; else ko "dev sur 0.0.0.0 a démarré (rc=$rc)"; fi
  if grep -q "GITACL_DEV_ALLOW_REMOTE" "$WORK/gateway-dev01.log"; then ok; else ko "message explicite absent"; fi
}
