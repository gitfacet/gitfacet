# shellcheck shell=bash
# Aides du banc de sécurité (docs/security/remediation-plan.md § 8.3). Chargé après
# tests/e2e/core/lib.sh (amont, josh, passerelles `dev`, assertions ok/ko/check).

# shellcheck disable=SC2034 # utilisé par les blocs (jwt.sh, dos.sh)
SEC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Marqueurs de secrets (§ 8.2).
MARK_UPSTREAM="SECRET-AMONT-7f3a9c"
MARK_CLI="SECRET-CLI-5e1b2d"
# Le banc core authentifie l'amont avec « jeton-de-service-amont » : valeur reprise comme marqueur
# (§ 8.2), en clair et dans l'en-tête Basic encodé.
MARK_CORE_TOKEN="jeton-de-service-amont"
MARK_CORE_BASIC="$(printf 'svc:%s' "$MARK_CORE_TOKEN" | base64 | tr -d '\r\n')"
MARKERS="$MARK_UPSTREAM $MARK_CLI $MARK_CORE_TOKEN $MARK_CORE_BASIC MARQUEUR-SECRET-GRILLE MARQUEUR-SECRET-AUDIT"
RESP_DIR="$WORK/responses"
mkdir -p "$RESP_DIR"
RESP_SEQ=0

CODE=""; HDRS=""; BODY=""
_auth_args() { # _auth_args <identité|anon|jwt:<jeton>> : en-tête Authorization en tableau AUTH
  AUTH=()
  case "$1" in
    anon) ;;
    jwt:*) AUTH=(-H "Authorization: Basic $(printf 'x:%s' "${1#jwt:}" | base64 | tr -d '\r\n')") ;;
    *) AUTH=(-H "Authorization: Basic $(printf '%s:%s' "$1" "$1" | base64 | tr -d '\r\n')") ;;
  esac
}
_next_resp() {
  RESP_SEQ=$((RESP_SEQ + 1))
  HDRS="$RESP_DIR/$RESP_SEQ.h"; BODY="$RESP_DIR/$RESP_SEQ.b"
}
# raw_get <identité|anon> <chemin brut> [options curl…] : CODE, HDRS, BODY ; chemin non normalisé.
raw_get() {
  local who="$1" path="$2"; shift 2
  _auth_args "$who"; _next_resp
  CODE="$(curl -g --path-as-is -s -m 30 -D "$HDRS" -o "$BODY" -w '%{http_code}' ${AUTH[@]+"${AUTH[@]}"} "$@" \
    "${GW_BASE:-$GW}$path")"
}
# raw_post <identité> <chemin> <type de contenu> <fichier> [options curl…]
raw_post() {
  local who="$1" path="$2" ctype="$3" file="$4"; shift 4
  _auth_args "$who"; _next_resp
  CODE="$(curl -g --path-as-is -s -m "${RAW_MAX_TIME:-60}" -D "$HDRS" -o "$BODY" -w '%{http_code}' \
    ${AUTH[@]+"${AUTH[@]}"} -H "Content-Type: $ctype" --data-binary "@$file" "$@" "${GW_BASE:-$GW}$path")"
}
# pkt <texte> : ligne au format Git (longueur hexadécimale sur 4 chiffres + texte).
pkt() { printf '%04x%s' $((${#1} + 4)) "$1"; }
# pkt_nul <avant> <après> : ligne contenant un octet nul entre les deux parties.
pkt_nul() { printf '%04x%s\0%s' $((${#1} + ${#2} + 5)) "$1" "$2"; }

# pack_of <dossier> <oid…> : paquet sur la sortie standard contenant exactement ces objets.
pack_of() {
  local dir="$1"; shift
  printf '%s\n' "$@" | git -C "$dir" pack-objects --stdout -q
}
# receive_body <ancien> <nouveau> <fichier paquet> <sortie> : demande git-receive-pack brute.
receive_body() {
  { pkt_nul "$1 $2 refs/heads/main" " report-status"; printf '0000'; cat "$3"; } >"$4"
}
# raw_push <identité> <ancien> <nouveau> <fichier paquet> [gzip] : annonce puis envoi.
raw_push() {
  local who="$1" old="$2" new="$3" pack="$4" gz="${5:-}" req
  raw_get "$who" "/private/depot.git/info/refs?service=git-receive-pack"
  req="$WORK/raw-push-$RESP_SEQ.req"
  receive_body "$old" "$new" "$pack" "$req"
  if [ "$gz" = gzip ]; then
    gzip -c "$req" >"$req.gz"
    raw_post "$who" /private/depot.git/git-receive-pack application/x-git-receive-pack-request "$req.gz" \
      -H "Content-Encoding: gzip"
  else
    raw_post "$who" /private/depot.git/git-receive-pack application/x-git-receive-pack-request "$req"
  fi
}
# raw_want <identité> <oid> : demande git-upload-pack v0 d'un seul objet.
raw_want() {
  local who="$1" oid="$2" req="$WORK/raw-want.req"
  { pkt "want $oid multi_ack side-band-64k"$'\n'; printf '0000'; pkt $'done\n'; } >"$req"
  raw_post "$who" /private/depot.git/git-upload-pack application/x-git-upload-pack-request "$req"
}
# forge_jwt <alg> <kid|-> <claims json> [clé] : jeton forgé (none, HS256, en-tête arbitraire).
# alg=none : signature vide ; HS256 : clé = contenu du fichier [clé] ; RAW:<json d'en-tête>.
forge_jwt() {
  python3 - "$@" <<'PY'
import base64, hashlib, hmac, json, sys
alg, kid, claims = sys.argv[1], sys.argv[2], sys.argv[3]
key = open(sys.argv[4], "rb").read() if len(sys.argv) > 4 else b""
b = lambda x: base64.urlsafe_b64encode(x).rstrip(b"=").decode()
if alg.startswith("RAW:"):
    header = json.loads(alg[4:])
else:
    header = {"alg": alg, "typ": "JWT"}
    if kid != "-":
        header["kid"] = kid
msg = b(json.dumps(header).encode()) + "." + b(claims.encode())
if header.get("alg") == "HS256":
    sig = b(hmac.new(key, msg.encode(), hashlib.sha256).digest())
else:
    sig = ""
print(msg + "." + sig)
PY
}
# oidc_code <jeton> : code HTTP de l'annonce avec Basic x:<jeton> (GW_BASE = passerelle oidc).
oidc_code() {
  raw_get "jwt:$1" "/private/depot.git/info/refs?service=git-upload-pack"
  printf '%s' "$CODE"
}
# assert_no_marker <libellé> <fichier…> : échec si un marqueur apparaît.
assert_no_marker() {
  local label="$1" f m hit=""; shift
  for f in "$@"; do
    [ -e "$f" ] || continue
    for m in $MARKERS; do
      if grep -a -q -F -- "$m" "$f" 2>/dev/null; then hit="$hit $m@$(basename "$f")"; fi
    done
  done
  if [ -z "$hit" ]; then ok; else ko "$label : marqueur trouvé :$hit"; fi
}
gw_rss() { ps -o rss= -p "$1" 2>/dev/null | tr -d ' '; }
# gw_pid <port> : processus passerelle qui écoute sur ce port.
gw_pid() { lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | head -1; }
hdr() { grep -i "^$1:" "$HDRS" | head -1 | cut -d: -f2- | tr -d '\r' | sed 's/^ //'; }
expect_code() { # expect_code <libellé> <codes acceptés…>
  local label="$1" c; shift
  for c in "$@"; do [ "$CODE" = "$c" ] && { ok; return 0; }; done
  ko "$label : code $CODE, attendu $*" "$(head -c 300 "$BODY" 2>/dev/null)"
}
not_5xx() { case "$CODE" in 5*|000) ko "$1 : code $CODE" ;; *) ok ;; esac; }
now_ms() { python3 -c 'import time; print(int(time.time()*1000))'; }
# mode_of <chemin> : droits en octal (ex. 700, 600), portable Linux/macOS.
mode_of() { python3 -c 'import os, sys; print(f"{os.stat(sys.argv[1]).st_mode & 0o7777:o}")' "$1"; }
# raw_http_header_file <url> <fichier_entetes> : GET HTTP/1.1 avec des en-têtes arbitrairement longs
# (contourne le plafond de ligne de `-H @fichier` dans curl 8.x) ; affiche le code HTTP ou 000.
raw_http_header_file() {
  python3 - "$1" "$2" <<'PY'
import re, socket, sys, urllib.parse
u = urllib.parse.urlsplit(sys.argv[1])
port = u.port or (443 if u.scheme == "https" else 80)
target = (u.path or "/") + (f"?{u.query}" if u.query else "")
lines = [f"GET {target} HTTP/1.1".encode("ascii"), f"Host: {u.netloc}".encode("ascii"), b"Connection: close"]
with open(sys.argv[2], "rb") as f:
    for raw in f:
        line = raw.rstrip(b"\r\n")
        if line:
            lines.append(line)
req = b"\r\n".join(lines) + b"\r\n\r\n"
with socket.create_connection((u.hostname, port), timeout=30) as sock:
    try:
        sock.sendall(req)
    except OSError:
        pass
    data = b""
    try:
        while b"\n" not in data:
            chunk = sock.recv(4096)
            if not chunk:
                break
            data += chunk
    except OSError:
        pass
m = re.match(rb"HTTP/\d\.\d\s+(\d{3})\b", data)
print(m.group(1).decode("ascii") if m else "000", end="")
PY
}

GW_BIN="$REPO_ROOT/server/target/debug/git-acl-gateway"
# sec_gateway <nom> [VAR=valeur…] : passerelle `dev` dont l'état n'est pas effacé (SEC_STATE pour
# le réutiliser). Écrit le port dans $WORK/port-<nom> et le processus dans $WORK/pid-<nom> ;
# rend 1 si elle n'est pas prête en 30 s. Variables par défaut identiques à start_gateway.
sec_gateway() {
  local name="$1" port state; shift
  port="$(free_port)"; state="${SEC_STATE:-$WORK/state-$name}"
  mkdir -p "$state"
  env IDENTITY_PROVIDER=dev UPSTREAM_BACKEND=local-git GITACL_LISTEN="127.0.0.1:$port" GITACL_JOSH_URL="$JOSH" \
    GITACL_REPO=private/depot GITACL_STATE_DIR="$state" \
    GITACL_UPSTREAM_USER=svc GITACL_UPSTREAM_TOKEN=jeton-de-service-amont \
    RUST_LOG="${RUST_LOG:-info}" NO_COLOR=1 "$@" \
    "$GW_BIN" >>"$WORK/gateway-$name.log" 2>&1 &
  echo "$!" >"$WORK/pid-$name"; echo "$port" >"$WORK/port-$name"
  local _i
  for _i in $(seq 1 150); do
    curl -fs -o /dev/null "http://127.0.0.1:$port/${SEC_WAIT:-ready}" && return 0
    kill -0 "$(cat "$WORK/pid-$name")" 2>/dev/null || break
    sleep 0.2
  done
  echo "passerelle $name pas prête :" >&2; tail -20 "$WORK/gateway-$name.log" >&2
  return 1
}
sec_stop() { # sec_stop <nom> [signal]
  local pid; pid="$(cat "$WORK/pid-$1" 2>/dev/null)" || return 0
  kill "-${2:-TERM}" "$pid" 2>/dev/null; wait "$pid" 2>/dev/null
  rm -f "$WORK/pid-$1"
}
# Toutes les passerelles du banc : celles de core (ports connus) et celles de sec_gateway.
sec_stop_all() {
  local f p
  for f in "$WORK"/pid-*; do [ -e "$f" ] && sec_stop "${f##*/pid-}"; done
  for p in ${GW_PORT:-} ${GW_SMALL_PORT:-}; do
    p="$(gw_pid "$p")"; [ -n "$p" ] && kill "$p" 2>/dev/null
  done
  return 0
}
