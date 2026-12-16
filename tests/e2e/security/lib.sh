# shellcheck shell=bash
# Security test harness helpers (docs/security/remediation-plan.md § 8.3). Loaded after
# tests/e2e/core/lib.sh (upstream, facet-engine, `dev` gateways, ok/ko/check assertions).

# shellcheck disable=SC2034 # used by the blocks (jwt.sh, dos.sh)
SEC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$SEC_DIR/../lib/mock_idp.sh"
# Secret markers (§ 8.2).
MARK_UPSTREAM="SECRET-AMONT-7f3a9c"
MARK_CLI="SECRET-CLI-5e1b2d"
# The core harness authenticates upstream with "jeton-de-service-amont": reused as a marker
# (§ 8.2), both in plaintext and in the encoded Basic header.
MARK_CORE_TOKEN="jeton-de-service-amont"
MARK_CORE_BASIC="$(printf 'svc:%s' "$MARK_CORE_TOKEN" | base64 | tr -d '\r\n')"
MARKERS="$MARK_UPSTREAM $MARK_CLI $MARK_CORE_TOKEN $MARK_CORE_BASIC MARQUEUR-SECRET-GRILLE MARQUEUR-SECRET-AUDIT"
RESP_DIR="$WORK/responses"
mkdir -p "$RESP_DIR"
RESP_SEQ=0

CODE=""; HDRS=""; BODY=""
_auth_args() { # _auth_args <identity|anon|jwt:<token>>: Authorization header in AUTH array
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
# raw_get <identity|anon> <raw path> [curl options...]: CODE, HDRS, BODY; unnormalized path.
raw_get() {
  local who="$1" path="$2"; shift 2
  _auth_args "$who"; _next_resp
  CODE="$(curl -g --path-as-is -s -m 30 -D "$HDRS" -o "$BODY" -w '%{http_code}' ${AUTH[@]+"${AUTH[@]}"} "$@" \
    "${GW_BASE:-$GW}$path")"
}
# raw_post <identity> <path> <content-type> <file> [curl options...]
raw_post() {
  local who="$1" path="$2" ctype="$3" file="$4"; shift 4
  _auth_args "$who"; _next_resp
  CODE="$(curl -g --path-as-is -s -m "${RAW_MAX_TIME:-60}" -D "$HDRS" -o "$BODY" -w '%{http_code}' \
    ${AUTH[@]+"${AUTH[@]}"} -H "Content-Type: $ctype" --data-binary "@$file" "$@" "${GW_BASE:-$GW}$path")"
}
# pkt <text>: Git pkt-line (4-digit hex length + text).
pkt() { printf '%04x%s' $((${#1} + 4)) "$1"; }
# pkt_nul <before> <after>: pkt-line containing a NUL byte between the two parts.
pkt_nul() { printf '%04x%s\0%s' $((${#1} + ${#2} + 5)) "$1" "$2"; }

# pack_of <dir> <oid...>: pack on stdout containing exactly these objects.
pack_of() {
  local dir="$1"; shift
  printf '%s\n' "$@" | git -C "$dir" pack-objects --stdout -q
}
# receive_body <old> <new> <pack file> <output>: raw git-receive-pack request.
receive_body() {
  { pkt_nul "$1 $2 refs/heads/main" " report-status"; printf '0000'; cat "$3"; } >"$4"
}
# raw_push <identity> <old> <new> <pack file> [gzip]: advertisement then push.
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
# raw_want <identity> <oid>: git-upload-pack v0 request for a single object.
raw_want() {
  local who="$1" oid="$2" req="$WORK/raw-want.req"
  { pkt "want $oid multi_ack side-band-64k"$'\n'; printf '0000'; pkt $'done\n'; } >"$req"
  raw_post "$who" /private/depot.git/git-upload-pack application/x-git-upload-pack-request "$req"
}
# forge_jwt <alg> <kid|-> <claims json> [key]: forged token (none, HS256, arbitrary header).
# alg=none: empty signature; HS256: key = content of [key] file; RAW:<header json>.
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
# oidc_code <token>: HTTP status of advertisement with Basic x:<token> (GW_BASE = oidc gateway).
oidc_code() {
  raw_get "jwt:$1" "/private/depot.git/info/refs?service=git-upload-pack"
  printf '%s' "$CODE"
}
# assert_no_marker <label> <file...>: fail if any secret marker appears.
assert_no_marker() {
  local label="$1" f m hit=""; shift
  for f in "$@"; do
    [ -e "$f" ] || continue
    for m in $MARKERS; do
      if grep -a -q -F -- "$m" "$f" 2>/dev/null; then hit="$hit $m@$(basename "$f")"; fi
    done
  done
  if [ -z "$hit" ]; then ok; else ko "$label: marker found:$hit"; fi
}
gw_rss() { ps -o rss= -p "$1" 2>/dev/null | tr -d ' '; }
# gw_pid <port>: gateway process listening on this port.
gw_pid() { lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | head -1; }
hdr() { grep -i "^$1:" "$HDRS" | head -1 | cut -d: -f2- | tr -d '\r' | sed 's/^ //'; }
expect_code() { # expect_code <label> <accepted codes...>
  local label="$1" c; shift
  for c in "$@"; do [ "$CODE" = "$c" ] && { ok; return 0; }; done
  ko "$label: code $CODE, expected $*" "$(head -c 300 "$BODY" 2>/dev/null)"
}
not_5xx() { case "$CODE" in 5*|000) ko "$1: code $CODE" ;; *) ok ;; esac; }
now_ms() { python3 -c 'import time; print(int(time.time()*1000))'; }
# mode_of <path>: permissions in octal (e.g. 700, 600), portable Linux/macOS.
mode_of() { python3 -c 'import os, sys; print(f"{os.stat(sys.argv[1]).st_mode & 0o7777:o}")' "$1"; }
# raw_http_header_file <url> <headers_file>: HTTP/1.1 GET with arbitrarily long headers
# (bypasses curl 8.x `-H @file` line-length cap); prints HTTP status code or 000.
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
# sec_gateway <name> [VAR=value...]: `dev` gateway whose state is preserved (set SEC_STATE to
# reuse it). Writes port to $WORK/port-<name> and PID to $WORK/pid-<name>; returns 1 if not
# ready within 30s. Default env vars match start_gateway.
sec_gateway() {
  local name="$1" port state; shift
  port="$(free_port)"; state="${SEC_STATE:-$WORK/state-$name}"
  mkdir -p "$state"
  env IDENTITY_PROVIDER=dev UPSTREAM_BACKEND=local-git GITACL_LISTEN="127.0.0.1:$port" GITACL_CACHE_DIR=/tmp/git-acl GITACL_STATE_DIR="$state" GITACL_UPSTREAM_URL="http://127.0.0.1:$(upstream_port)" \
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
  echo "gateway $name not ready:" >&2; tail -20 "$WORK/gateway-$name.log" >&2
  return 1
}
sec_stop() { # sec_stop <name> [signal]
  local pid; pid="$(cat "$WORK/pid-$1" 2>/dev/null)" || return 0
  kill "-${2:-TERM}" "$pid" 2>/dev/null; wait "$pid" 2>/dev/null
  rm -f "$WORK/pid-$1"
}
# All harness gateways: core gateways (known ports) and sec_gateway instances.
sec_stop_all() {
  local f p
  for f in "$WORK"/pid-*; do [ -e "$f" ] && sec_stop "${f##*/pid-}"; done
  for p in ${GW_PORT:-} ${GW_SMALL_PORT:-}; do
    p="$(gw_pid "$p")"; [ -n "$p" ] && kill "$p" 2>/dev/null
  done
  return 0
}
