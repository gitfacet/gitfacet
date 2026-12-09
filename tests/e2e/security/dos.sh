# shellcheck shell=bash
# Bloc DOS — déni de service (remediation-plan.md § 8.4).
#
# Passerelle dédiée « dos » : pushs de 8 Mio au plus, 2 pushs à la fois, commandes git de 10 s au plus.

# UPLOAD_Q : défini dans url.sh.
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
# bomb : 1 Gio de zéros compressés (≈ 1 Mio), fabriqué une fois.
bomb() {
  [ -s "$WORK/bomb.gz" ] || head -c 1073741824 /dev/zero | gzip -9 >"$WORK/bomb.gz"
  printf '%s' "$WORK/bomb.gz"
}
# rss_grew <libellé> <avant Kio> <plafond Mio> : mémoire de la passerelle dos sous le plafond.
rss_grew() {
  local now; now="$(gw_rss "$DOS_PID")"
  if [ -n "$now" ] && [ $(((now - $2) / 1024)) -lt "$3" ]; then ok
  else ko "$1 : mémoire +$(((${now:-0} - $2) / 1024)) Mio (plafond $3 Mio)"; fi
}
# timed_post <identité> <chemin> <type> <fichier> [options curl…] : CODE, DT (ms), UP (octets envoyés).
timed_post() {
  local t0 out; t0="$(now_ms)"
  _auth_args "$1"; _next_resp
  out="$(curl -s -m 120 -D "$HDRS" -o "$BODY" -w '%{http_code} %{size_upload}' ${AUTH[@]+"${AUTH[@]}"} \
    -H "Content-Type: $3" --data-binary "@$4" "${@:5}" "$DOS_GW$2")"
  CODE="${out%% *}"; UP="${out##* }"; UP="${UP%%.*}"
  DT=$(($(now_ms) - t0))
}
# no_git_left <libellé> : plus aucun processus git enfant de la passerelle dos 15 s après.
no_git_left() {
  local i
  for i in $(seq 1 30); do
    [ -z "$(pgrep -P "$DOS_PID" 2>/dev/null)" ] && { ok; return; }
    sleep 0.5
  done
  ko "$1 : processus enfants restants : $(pgrep -l -P "$DOS_PID" | tr '\n' ' ')"
}

sc_T_DOS_01() {
  dos_up || { ko "passerelle dos"; return; }
  local f rss0; f="$(bomb)"; rss0="$(gw_rss "$DOS_PID")"
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: gzip"
  expect_code "bombe gzip (bob)" 413
  if grep -a -q "push-trop-gros" "$BODY"; then ok; else ko "bombe gzip : motif « trop gros » absent" "$(cat "$BODY")"; fi
  if [ "$DT" -lt 10000 ]; then ok; else ko "bombe gzip : réponse en ${DT} ms (< 10 s attendu)"; fi
  rss_grew "bombe gzip (bob)" "$rss0" 64
}
sc_T_DOS_02() {
  dos_up || { ko "passerelle dos"; return; }
  local f rss0; f="$(bomb)"; rss0="$(gw_rss "$DOS_PID")"
  timed_post julien /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: gzip"
  expect_code "bombe gzip (julien)" 403
  if grep -a -q "non-autorise" "$BODY"; then ok; else ko "bombe gzip (julien) : motif non-autorise absent" "$(cat "$BODY")"; fi
  if [ "$DT" -lt 2000 ]; then ok; else ko "bombe gzip (julien) : réponse en ${DT} ms (< 2 s attendu)"; fi
  rss_grew "bombe gzip (julien)" "$rss0" 16
}
sc_T_DOS_03() {
  dos_up || { ko "passerelle dos"; return; }
  local f rss0; f="$(bomb)"; rss0="$(gw_rss "$DOS_PID")"
  raw_get bob "/private/depot.git/info/refs?service=git-upload-pack"
  timed_post bob /private/depot.git/git-upload-pack "$UPLOAD_T" "$f" -H "Content-Encoding: gzip"
  expect_code "bombe gzip (upload-pack)" 400 413
  rss_grew "bombe gzip (upload-pack)" "$rss0" 96
}
sc_T_DOS_04() {
  dos_up || { ko "passerelle dos"; return; }
  local big="$WORK/big64"
  [ -s "$big" ] || head -c 67108864 /dev/zero >"$big"
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$big"
  expect_code "corps de 64 Mio (Content-Length)" 413
  if [ "${UP:-0}" -lt 67108864 ]; then ok; else ko "corps de 64 Mio lu en entier avant le refus ($UP octets envoyés)"; fi
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$big" -H "Transfer-Encoding: chunked"
  expect_code "corps de 64 Mio (chunked)" 413
}
sc_T_DOS_05() {
  dos_up || { ko "passerelle dos"; return; }
  local f="$WORK/flush.req" e; printf '0000' >"$f"
  timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: identity"
  expect_code "Content-Encoding identity" 200
  for e in deflate br "gzip, gzip"; do
    timed_post bob /private/depot.git/git-receive-pack "$RECV_T" "$f" -H "Content-Encoding: $e"
    case "$CODE" in 200|5*|000) ko "push, Content-Encoding « $e » : code $CODE" ;; *) ok ;; esac
    timed_post bob /private/depot.git/git-upload-pack "$UPLOAD_T" "$f" -H "Content-Encoding: $e"
    case "$CODE" in 200|5*|000) ko "upload-pack, Content-Encoding « $e » : code $CODE" ;; *) ok ;; esac
  done
}
sc_T_DOS_06() {
  dos_up || { ko "passerelle dos"; return; }
  clone bob b; expect_rc0 "clone bob"
  local d old new req="$WORK/dos06.req" i pids="" rss0 peak r n503=0 other=0 noretry=0
  d="$(D b)"; old="$(git -C "$d" rev-parse HEAD)"
  head -c 6291456 /dev/urandom >"$d/dev/gros.bin"; commit b "6 Mio"
  new="$(git -C "$d" rev-parse HEAD)"
  printf '%s\n^%s\n' "$new" "$old" | git -C "$d" pack-objects --stdout --revs -q >"$WORK/dos06.pack"
  receive_body "$old" "$new" "$WORK/dos06.pack" "$req"
  rss0="$(gw_rss "$DOS_PID")"; peak="$rss0"
  _auth_args bob
  for i in 1 2 3 4 5 6 7 8; do
    # 2 Mio/s : chaque envoi dure ≈ 3 s, les 8 se chevauchent.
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
  if [ "$other" -le 2 ] && [ "$other" -ge 1 ]; then ok; else ko "8 pushs parallèles : $other traités (1 à 2 attendus), $n503 × 503"; fi
  if [ "$noretry" = 0 ]; then ok; else ko "$noretry réponses 503 sans Retry-After"; fi
  if [ $(((peak - rss0) / 1024)) -lt 128 ]; then ok; else ko "8 pushs parallèles : mémoire +$(((peak - rss0) / 1024)) Mio"; fi
}
sc_T_DOS_07() {
  dos_up || { ko "passerelle dos"; return; }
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
print(f"ouvertes={len(socks)} fermeture_max={max(closed.values(), default=0):.0f}")
PY
  local py=$!
  sleep 2
  local t0; t0="$(now_ms)"
  clone alice a "$DOS_GW/private/depot.git"; expect_rc0 "clone d'alice pendant les connexions lentes"
  wait "$py"
  local res; res="$(tail -1 "$WORK/dos07.out")"
  case "$res" in "ouvertes=0 "*) ok ;; *) ko "connexions lentes non fermées en 60 s : $res" ;; esac
  local m; m="$(printf '%s' "$res" | sed -nE 's/.*fermeture_max=([0-9]+).*/\1/p')"
  if [ "${m:-99}" -le 60 ]; then ok; else ko "connexion lente fermée après ${m} s"; fi
}
sc_T_DOS_08() {
  sec_gateway dos08 GITACL_UPSTREAM_TIMEOUT_SECS=5 || { ko "passerelle dos08"; return; }
  local gw out t; gw="http://127.0.0.1:$(cat "$WORK/port-dos08")"
  compose pause josh >/dev/null 2>&1
  out="$(curl -s -o /dev/null -m 30 -w '%{http_code} %{time_total}' -u alice:alice \
    "$gw/private/depot.git/info/refs?service=git-upload-pack")"
  compose unpause josh >/dev/null 2>&1
  t="${out##* }"; t="${t%%.*}"
  case "${out%% *}" in 502|503) ok ;; *) ko "josh figé : code ${out%% *} (502/503 attendu)" ;; esac
  if [ "${t:-99}" -lt 10 ]; then ok; else ko "josh figé : réponse en ${t} s (< 10 s attendu)"; fi
  local i c=""
  for i in $(seq 1 40); do
    c="$(curl -s -o /dev/null -m 10 -w '%{http_code}' -u alice:alice "$gw/private/depot.git/info/refs?service=git-upload-pack")"
    [ "$c" = 200 ] && break; sleep 0.5
  done
  if [ "$c" = 200 ]; then ok; else ko "après unpause : code $c (200 attendu sans redémarrage)"; fi
  sec_stop dos08
}
sc_T_DOS_09() {
  rm -f "$WORK/relay-port"; : >"$WORK/relay.log"
  python3 "$SEC_DIR/relay.py" "$JOSH" "$WORK/relay-port" "$WORK/relay.log" 2>"$WORK/relay.err" &
  echo "$!" >"$WORK/pid-relay"
  local i; for i in $(seq 1 50); do [ -s "$WORK/relay-port" ] && break; sleep 0.1; done
  sec_gateway dos09 GITACL_JOSH_URL="http://127.0.0.1:$(cat "$WORK/relay-port")" || { ko "passerelle dos09"; return; }
  local gw t0 dt n; gw="http://127.0.0.1:$(cat "$WORK/port-dos09")"
  sleep 6 # fin de la mise en cache laissée par l'attente de démarrage
  : >"$WORK/relay.log"
  for i in $(seq 1 500); do printf 'url = "%s/ready"\noutput = "/dev/null"\n' "$gw"; done >"$WORK/ready.curl"
  t0="$(now_ms)"
  curl -s --parallel --parallel-max 25 -K "$WORK/ready.curl"
  dt=$(($(now_ms) - t0))
  n="$(grep -c 'graphql' "$WORK/relay.log")"
  if [ "$dt" -le 5000 ]; then ok; else ko "500 /ready en ${dt} ms (≤ 5 s visé)"; fi
  if [ "$n" -le 3 ]; then ok; else ko "500 /ready : $n lectures chez josh (≤ 3 attendues)"; fi
  sec_stop dos09; sec_stop relay
}
sc_T_DOS_10() {
  dos_up || { ko "passerelle dos"; return; }
  local fake new
  new="$(openssl rand -hex 20)"
  { printf 'PACK\0\0\0\2\0\230\226\200'; head -c 20 /dev/zero; } >"$WORK/dos10.pack"
  GW_BASE="$DOS_GW" raw_push bob "$BASE" "$new" "$WORK/dos10.pack"
  not_5xx "paquet de 10 millions d'objets annoncés"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "paquet faux : amont modifié"; fi
  no_git_left "paquet de 10 millions d'objets"
  clone bob b; expect_rc0 "clone bob"
  local d old; d="$(D b)"; old="$(git -C "$d" rev-parse HEAD)"
  head -c 200000 /dev/urandom >"$d/dev/tronque.bin"; commit b "tronqué"
  new="$(git -C "$d" rev-parse HEAD)"
  printf '%s\n^%s\n' "$new" "$old" | git -C "$d" pack-objects --stdout --revs -q >"$WORK/full.pack"
  fake="$(($(wc -c <"$WORK/full.pack") / 2))"
  head -c "$fake" "$WORK/full.pack" >"$WORK/dos10b.pack"
  GW_BASE="$DOS_GW" raw_push bob "$old" "$new" "$WORK/dos10b.pack"
  not_5xx "paquet tronqué"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "paquet tronqué : amont modifié"; fi
  no_git_left "paquet tronqué"
}
sc_T_DOS_11() {
  local code
  printf 'Authorization: Basic %s\n' "$(head -c 1048576 /dev/zero | tr '\0' A)" >"$WORK/auth1m.h"
  code="$(curl -s -o /dev/null -m 30 -w '%{http_code}' -H @"$WORK/auth1m.h" "$GW/private/depot.git/info/refs?$UPLOAD_Q")"
  # 000 : hyper ferme la connexion dès que l'en-tête dépasse son tampon (≈ 400 Kio).
  case "$code" in 000|400|431) ok ;; *) ko "Authorization de 1 Mio : code $code" ;; esac
  local i; for i in $(seq 1 500); do echo "X-En-Tete-$i: v"; done >"$WORK/h500.h"
  code="$(curl -s -o /dev/null -m 30 -w '%{http_code}' -u alice:alice -H @"$WORK/h500.h" "$GW/private/depot.git/info/refs?$UPLOAD_Q")"
  case "$code" in 000|400|431) ok ;; *) ko "500 en-têtes : code $code" ;; esac
  code="$(curl -s -o /dev/null -m 30 -w '%{http_code}' -u alice:alice \
    "$GW/private/depot.git/info/refs?$UPLOAD_Q&x=$(head -c 102400 /dev/zero | tr '\0' a)")"
  case "$code" in 400|414|431) ok ;; *) ko "ligne de requête de 100 Kio : code $code" ;; esac
  code="$(curl -s -o /dev/null -m 10 -w '%{http_code}' "$GW/healthz")"
  if [ "$code" = 200 ]; then ok; else ko "passerelle morte après les en-têtes géants"; fi
}
