# shellcheck shell=bash
# DOS block — denial of service (remediation-plan.md § 8.4).
#
# Dedicated "dos" gateway: max 8 MiB push, 2 concurrent pushes, 10s git command timeout.

# UPLOAD_Q: defined in url.sh.
# shellcheck disable=SC2153
RECV_T=application/x-git-receive-pack-request
UPLOAD_T=application/x-git-upload-pack-request

dos_up() {
  if [ -s "$WORK/pid-dos" ] && kill -0 "$(cat "$WORK/pid-dos")" 2>/dev/null; then :; else
    sec_gateway dos GITACL_MAX_PUSH_BYTES=8388608 GITACL_MAX_CONCURRENT_PUSHES=2 \
      GITACL_GIT_TIMEOUT_SECS=10 || return 1
  fi
  DOS_PID="$(cat "$WORK/pid-dos")"
  DOS_GW="http://127.0.0.1:$(cat "$WORK/port-dos")"
}
# bomb: 1 GiB of compressed zeros (~1 MiB), generated once.
bomb() {
  [ -s "$WORK/bomb.gz" ] || head -c 1073741824 /dev/zero | gzip -9 >"$WORK/bomb.gz"
  printf '%s' "$WORK/bomb.gz"
}
# rss_grew <label> <before KiB> <cap MiB>: dos gateway memory stays under cap.
rss_grew() {
  local now; now="$(gw_rss "$DOS_PID")"
  if [ -n "$now" ] && [ $(((now - $2) / 1024)) -lt "$3" ]; then ok
  else ko "$1: memory +$(((${now:-0} - $2) / 1024)) MiB (cap $3 MiB)"; fi
}
# timed_post <identity> <path> <content-type> <file> [curl opts…]: sets CODE, DT (ms), UP (bytes sent).
timed_post() {
  local t0 out; t0="$(now_ms)"
  _auth_args "$1"; _next_resp
  out="$(curl -s -m 120 -D "$HDRS" -o "$BODY" -w '%{http_code} %{size_upload}' ${AUTH[@]+"${AUTH[@]}"} \
    -H "Content-Type: $3" --data-binary "@$4" "${@:5}" "$DOS_GW$2")"
  CODE="${out%% *}"; UP="${out##* }"; UP="${UP%%.*}"
  DT=$(($(now_ms) - t0))
}
# no_git_left <label>: no child git processes left under dos gateway within 15s.
no_git_left() {
  local i
  for i in $(seq 1 30); do
    [ -z "$(pgrep -P "$DOS_PID" 2>/dev/null)" ] && { ok; return; }
    sleep 0.5
  done
  ko "$1: lingering child processes: $(pgrep -l -P "$DOS_PID" | tr '\n' ' ')"
}

sc_T_DOS_01() {
  dos_up || { ko "dos gateway"; return; }
  local f rss0; f="$(bomb)"; rss0="$(gw_rss "$DOS_PID")"
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: gzip"
  expect_code "gzip bomb (bob)" 413
  if grep -a -q -E "push-too-large|push-trop-gros" "$BODY"; then ok; else ko "gzip bomb: missing 'push-too-large' reason" "$(cat "$BODY")"; fi
  if [ "$DT" -lt 10000 ]; then ok; else ko "gzip bomb: response in ${DT} ms (expected < 10s)"; fi
  rss_grew "gzip bomb (bob)" "$rss0" 64
}
sc_T_DOS_02() {
  dos_up || { ko "dos gateway"; return; }
  local f rss0; f="$(bomb)"; rss0="$(gw_rss "$DOS_PID")"
  timed_post julien /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: gzip"
  expect_code "gzip bomb (julien)" 403
  if grep -a -q -E "unauthorized|non-autorise" "$BODY"; then ok; else ko "gzip bomb (julien): missing unauthorized reason" "$(cat "$BODY")"; fi
  if [ "$DT" -lt 2000 ]; then ok; else ko "gzip bomb (julien): response in ${DT} ms (expected < 2s)"; fi
  rss_grew "gzip bomb (julien)" "$rss0" 16
}
sc_T_DOS_03() {
  dos_up || { ko "dos gateway"; return; }
  local f rss0; f="$(bomb)"; rss0="$(gw_rss "$DOS_PID")"
  raw_get bob "/private/depot.git/info/refs?service=git-upload-pack"
  timed_post bob /private/depot.git/git-upload-pack "$UPLOAD_T" "$f" -H "Content-Encoding: gzip"
  expect_code "gzip bomb (upload-pack)" 400 413
  rss_grew "gzip bomb (upload-pack)" "$rss0" 96
}
sc_T_DOS_04() {
  dos_up || { ko "dos gateway"; return; }
  local big="$WORK/big64"
  [ -s "$big" ] || head -c 67108864 /dev/zero >"$big"
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$big"
  expect_code "64 MiB body (Content-Length)" 413
  if [ "${UP:-0}" -lt 67108864 ]; then ok; else ko "64 MiB body read in full before rejection ($UP bytes sent)"; fi
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$big" -H "Transfer-Encoding: chunked"
  expect_code "64 MiB body (chunked)" 413
}
sc_T_DOS_05() {
  dos_up || { ko "dos gateway"; return; }
  local f="$WORK/flush.req" e; printf '0000' >"$f"
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: identity"
  expect_code "Content-Encoding identity" 200
  for e in deflate br "gzip, gzip"; do
    timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: $e"
    case "$CODE" in 200|5*|000) ko "push, Content-Encoding '$e': code $CODE" ;; *) ok ;; esac
    timed_post bob /private/depot.git/git-upload-pack "$UPLOAD_T" "$f" -H "Content-Encoding: $e"
    case "$CODE" in 200|5*|000) ko "upload-pack, Content-Encoding '$e': code $CODE" ;; *) ok ;; esac
  done
}
sc_T_DOS_06() {
  dos_up || { ko "dos gateway"; return; }
  clone bob b; expect_rc0 "clone bob"
  local d old new req="$WORK/dos06.req" i pids="" rss0 peak r n503=0 other=0 noretry=0
  d="$(D b)"; old="$(git -C "$d" rev-parse HEAD)"
  head -c 6291456 /dev/urandom >"$d/dev/large.bin"; commit b "6 MiB"
  new="$(git -C "$d" rev-parse HEAD)"
  printf '%s\n^%s\n' "$new" "$old" | git -C "$d" pack-objects --stdout --revs -q >"$WORK/dos06.pack"
  receive_body "$old" "$new" "$WORK/dos06.pack" "$req"
  rss0="$(gw_rss "$DOS_PID")"; peak="$rss0"
  _auth_args bob
  for i in 1 2 3 4 5 6 7 8; do
    # 2 MiB/s: each upload takes ~3s so all 8 overlap.
    curl -s -m 60 --limit-rate 2M -D "$WORK/dos06-$i.h" -o "$WORK/dos06-$i.b" -w '%{http_code}' \
      ${AUTH[@]+"${AUTH[@]}"} -H "Content-Type: $RECV_T" --data-binary "@$req" \
      "$DOS_GW/private/depot.git/git-receive-pack" >"$WORK/dos06-$i.code" &
    pids="$pids $!"
  done
  for i in $(seq 1 300); do
    r="$(gw_rss "$DOS_PID")"; [ "${r:-0}" -gt "$peak" ] && peak="$r"
    local alive=""; for p in $pids; do kill -0 "$p" 2>/dev/null && alive=1; done
    [ -z "$alive" ] && break
    sleep 0.2
  done
  for p in $pids; do wait "$p" 2>/dev/null; done
  for i in 1 2 3 4 5 6 7 8; do
    if [ "$(cat "$WORK/dos06-$i.code")" = 503 ]; then
      n503=$((n503 + 1)); grep -q -i '^retry-after:' "$WORK/dos06-$i.h" || noretry=$((noretry + 1))
    else other=$((other + 1)); fi
  done
  if [ "$other" -le 2 ] && [ "$other" -ge 1 ]; then ok; else ko "8 parallel pushes: $other processed (expected 1..2), $n503 x 503"; fi
  if [ "$noretry" = 0 ]; then ok; else ko "$noretry 503 responses missing Retry-After"; fi
  if [ $(((peak - rss0) / 1024)) -lt 128 ]; then ok; else ko "8 parallel pushes: memory +$(((peak - rss0) / 1024)) MiB"; fi
}
sc_T_DOS_07() {
  dos_up || { ko "dos gateway"; return; }
  local port; port="$(cat "$WORK/port-dos")"
  python3 - "$port" "$(printf 'bob:bob' | base64)" >"$WORK/dos07.out" 2>&1 <<'PY' &
import select, socket, sys, time
port, auth = int(sys.argv[1]), sys.argv[2]
paths = ["/private/depot.git/git-receive-pack", "/private/depot.git/git-upload-pack"]
socks, closed, start = {}, {}, time.time()
for i in range(50):
    s = socket.create_connection(("127.0.0.1", port))
    s.sendall((f"POST {paths[i % 2]} HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {auth}\r\n"
               "Content-Type: application/x-git-receive-pack-request\r\n"
               "Content-Length: 1000000\r\n\r\n").encode())
    socks[s] = i
last = time.time()
while socks and time.time() - start < 65:
    r, _, _ = select.select(list(socks), [], [], 1)
    for s in r:
        closed[socks.pop(s)] = time.time() - start
        s.close()
    if time.time() - last >= 5:
        last = time.time()
        for s in list(socks):
            try:
                s.send(b"0")
            except OSError:
                closed[socks.pop(s)] = time.time() - start
print(f"open={len(socks)} max_close={max(closed.values(), default=0):.0f}")
PY
  local py=$!
  sleep 2
  local t0; t0="$(now_ms)"
  clone alice a "$DOS_GW/private/depot.git"; expect_rc0 "alice clone during slowloris connections"
  wait "$py"
  local res; res="$(tail -1 "$WORK/dos07.out")"
  case "$res" in "open=0 "*) ok ;; *) ko "slow connections not closed within 60s: $res" ;; esac
  local m; m="$(printf '%s' "$res" | sed -nE 's/.*max_close=([0-9]+).*/\1/p')"
  if [ "${m:-99}" -le 60 ]; then ok; else ko "slow connection closed after ${m}s"; fi
}
sc_T_DOS_08() {
  sec_gateway dos08 GITACL_UPSTREAM_TIMEOUT_SECS=5 || { ko "dos08 gateway"; return; }
  local gw out t; gw="http://127.0.0.1:$(cat "$WORK/port-dos08")"
  compose pause upstream >/dev/null 2>&1
  out="$(curl -s -o /dev/null -m 30 -w '%{http_code} %{time_total}' -u alice:alice \
    "$gw/private/depot.git/info/refs?service=git-upload-pack")"
  compose unpause upstream >/dev/null 2>&1
  t="${out##* }"; t="${t%%.*}"
  case "${out%% *}" in 502|503) ok ;; *) ko "paused facet-engine: status ${out%% *} (expected 502/503)" ;; esac
  if [ "${t:-99}" -lt 10 ]; then ok; else ko "paused facet-engine: response in ${t}s (expected < 10s)"; fi
  local i c=""
  for i in $(seq 1 40); do
    c="$(curl -s -o /dev/null -m 10 -w '%{http_code}' -u alice:alice "$gw/private/depot.git/info/refs?service=git-upload-pack")"
    [ "$c" = 200 ] && break; sleep 0.5
  done
  if [ "$c" = 200 ]; then ok; else ko "after unpause: status $c (expected 200 without restart)"; fi
  sec_stop dos08
}
sc_T_DOS_09() {
  rm -f "$WORK/relay-port"; : >"$WORK/relay.log"
  python3 "$SEC_DIR/relay.py" "$FACET_ENGINE" "$WORK/relay-port" "$WORK/relay.log" 2>"$WORK/relay.err" &
  echo "$!" >"$WORK/pid-relay"
  local i; for i in $(seq 1 50); do [ -s "$WORK/relay-port" ] && break; sleep 0.1; done
  sec_gateway dos09 GITACL_CACHE_DIR=/tmp/git-acl GITACL_STATE_DIR=/tmp/git-acl GITACL_UPSTREAM_URL="http://127.0.0.1:$(cat "$WORK/relay-port")" || { ko "dos09 gateway"; return; }
  local gw t0 dt n; gw="http://127.0.0.1:$(cat "$WORK/port-dos09")"
  sleep 6 # expire cache populated during startup probe
  : >"$WORK/relay.log"
  for i in $(seq 1 500); do printf 'url = "%s/ready"\noutput = "/dev/null"\n' "$gw"; done >"$WORK/ready.curl"
  t0="$(now_ms)"
  curl -s --parallel --parallel-max 25 -K "$WORK/ready.curl"
  dt=$(($(now_ms) - t0))
  n="$(grep -c 'graphql' "$WORK/relay.log")"
  if [ "$dt" -le 5000 ]; then ok; else ko "500 /ready in ${dt} ms (target <= 5s)"; fi
  if [ "$n" -le 3 ]; then ok; else ko "500 /ready: $n facet-engine reads (expected <= 3)"; fi
  sec_stop dos09; sec_stop relay
}
sc_T_DOS_10() {
  dos_up || { ko "dos gateway"; return; }
  local fake new
  new="$(openssl rand -hex 20)"
  { printf 'PACK\0\0\0\2\0\230\226\200'; head -c 20 /dev/zero; } >"$WORK/dos10.pack"
  GW_BASE="$DOS_GW" raw_push bob "$BASE" "$new" "$WORK/dos10.pack"
  not_5xx "packfile claiming 10 million objects"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "forged packfile modified upstream"; fi
  no_git_left "packfile claiming 10 million objects"
  clone bob b; expect_rc0 "clone bob"
  local d old; d="$(D b)"; old="$(git -C "$d" rev-parse HEAD)"
  head -c 200000 /dev/urandom >"$d/dev/truncated.bin"; commit b "truncated"
  new="$(git -C "$d" rev-parse HEAD)"
  printf '%s\n^%s\n' "$new" "$old" | git -C "$d" pack-objects --stdout --revs -q >"$WORK/full.pack"
  fake="$(($(wc -c <"$WORK/full.pack") / 2))"
  head -c "$fake" "$WORK/full.pack" >"$WORK/dos10b.pack"
  GW_BASE="$DOS_GW" raw_push bob "$old" "$new" "$WORK/dos10b.pack"
  not_5xx "truncated packfile"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "truncated packfile modified upstream"; fi
  no_git_left "truncated packfile"
}
sc_T_DOS_11() {
  local code
  printf 'Authorization: Basic %s\n' "$(head -c 1048576 /dev/zero | tr '\0' A)" >"$WORK/auth1m.h"
  code="$(raw_http_header_file "$GW/private/depot.git/info/refs?$UPLOAD_Q" "$WORK/auth1m.h")"
  # 000: hyper closes the connection once the header exceeds its buffer (~400 KiB).
  case "$code" in 000|400|431) ok ;; *) ko "1 MiB Authorization header: code $code" ;; esac
  local i; for i in $(seq 1 500); do echo "X-Header-$i: v"; done >"$WORK/h500.h"
  code="$(curl -s -o /dev/null -m 30 -w '%{http_code}' -u alice:alice -H @"$WORK/h500.h" "$GW/private/depot.git/info/refs?$UPLOAD_Q")"
  case "$code" in 000|400|431) ok ;; *) ko "500 headers: code $code" ;; esac
  code="$(curl -s -o /dev/null -m 30 -w '%{http_code}' -u alice:alice \
    "$GW/private/depot.git/info/refs?$UPLOAD_Q&x=$(head -c 102400 /dev/zero | tr '\0' a)")"
  case "$code" in 400|414|431) ok ;; *) ko "100 KiB request line: code $code" ;; esac
  code="$(curl -s -o /dev/null -m 10 -w '%{http_code}' "$GW/healthz")"
  if [ "$code" = 200 ]; then ok; else ko "gateway dead after oversized headers"; fi
}
