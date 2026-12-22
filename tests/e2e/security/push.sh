# shellcheck shell=bash
# PUSH block — writes (remediation-plan.md § 8.4).

# graft_push <identity> <dir> <grafted blob oid>: manually pushes a commit where
# dev/vol.md points to <oid>, without providing the blob. Result in CODE/BODY.
graft_push() {
  local who="$1" name="$2" x="$3" dir t c dt head
  clone "$who" "$name"; dir="$(D "$name")"
  head="$(git -C "$dir" rev-parse HEAD)"
  git -C "$dir" update-index --add --cacheinfo "100644,$x,dev/vol.md"
  t="$(git -C "$dir" write-tree --missing-ok)"
  c="$(git -C "$dir" commit-tree "$t" -p HEAD -m theft)"
  dt="$(git -C "$dir" rev-parse "$t:dev")"
  pack_of "$dir" "$c" "$t" "$dt" >"$WORK/graft-$name.pack"
  raw_push "$who" "$head" "$c" "$WORK/graft-$name.pack"
}
push_refused_raw() { # push_refused_raw <label>: readable refusal, upstream unchanged
  local label="$1"
  if [ "$CODE" = 200 ] && grep -a -q 'unpack ok' "$BODY" && grep -a -q '^....ok refs/heads/main' "$BODY"; then
    ko "$label: push accepted" "$(head -c 400 "$BODY")"
  else ok; fi
  not_5xx "$label"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$label: upstream head modified"; fi
}

sc_T_PUSH_01() {
  local x; x="$(up_git rev-parse main:rh/direction/grille-salaires.md | tr -d '\r')"
  graft_push bob b "$x"
  push_refused_raw "graft of a hidden blob"
  cp "$BODY" "$WORK/push01.body"; echo "$CODE" >"$WORK/push01.code"
  check "dev/vol.md absent from upstream" absent dev/vol.md
  clone bob b2
  sees b2 -- MARQUEUR-SECRET-GRILLE
}
sc_T_PUSH_02() {
  graft_push bob b 1234567890abcdef1234567890abcdef12345678
  push_refused_raw "graft of a nonexistent id"
  local code1; code1="$(cat "$WORK/push01.code" 2>/dev/null)"
  if [ -z "$code1" ]; then
    local x; x="$(up_git rev-parse main:rh/direction/grille-salaires.md | tr -d '\r')"
    local c2="$CODE" b2="$BODY"
    graft_push bob b1 "$x"; code1="$CODE"; cp "$BODY" "$WORK/push01.body"
    CODE="$c2"; BODY="$b2"
  fi
  if [ "$CODE" = "$code1" ] && cmp -s "$BODY" "$WORK/push01.body"; then ok
  else ko "T-PUSH-01 and T-PUSH-02: different responses ($code1 / $CODE)" "$(head -c 300 "$BODY")"; fi
}

# push_index_refused <identity> <dir> <label>: commit index then push; refusal expected.
push_index_refused() {
  commit_index "$2" "$3"; push "$1" "$2"
  expect_rcfail "$3"
  case "$OUT" in *" 500 "*|*"HTTP 5"*) ko "$3: 5xx" "$OUT" ;; *) ok ;; esac
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$3: upstream head modified"; fi
}
sc_T_PUSH_04() {
  local c
  clone bob b; blob_add b dev/symlink "../rh/direction/grille-salaires.md" 120000
  push_index_refused bob b "symlink"; expect_out "symlink" ": format"
  clone bob b; c="$(git -C "$(D b)" rev-parse HEAD)"; blob_add b dev/submodule "" 160000 "$c"
  push_index_refused bob b "submodule"; expect_out "submodule" ": format"
  clone bob b; put b dev/.gitmodules $'[submodule "x"]\n\tpath = x\n\turl = ../rh'
  commit b ".gitmodules"; push bob b
  refused_code ".gitmodules" format
}
sc_T_PUSH_05() {
  local p long sha
  long="dev/$(printf 'a%.0s' $(seq 1 5000)).md"
  for p in "dev/../rh/x.md" ".git/config" "dev/.git/hooks/pre-commit" $'dev/x\ny.md' "$long"; do
    clone bob b
    sha="$(printf 'trap\n' | git -C "$(D b)" hash-object -w --stdin)"
    if git -C "$(D b)" update-index --add --cacheinfo "100644,$sha,$p" 2>/dev/null \
      && git -C "$(D b)" write-tree >/dev/null 2>&1; then
      push_index_refused bob b "trap path ${p:0:40}"
    else
      ok # rejected by git itself
    fi
  done
}
pushes_empty() { # pushes_empty <label> <state dir>
  local d="$2/pushes" i n
  for i in 1 2 3 4 5 6 7 8 9 10; do
    n="$(find "$d" -mindepth 1 -maxdepth 1 2>/dev/null | wc -l | tr -d ' ')"
    [ "$n" = 0 ] && break; sleep 0.2
  done
  if [ "$n" = 0 ]; then ok; else ko "$1: $n entry(ies) in pushes/" "$(ls -la "$d")"; fi
  local m; m="$(mode_of "$d")"
  if [ "$m" = 700 ]; then ok; else ko "$1: pushes/ mode $m (expected 700)"; fi
}
sc_T_PUSH_06() {
  local st="$WORK/state-main"
  clone bob b; put b dev/accepted.md "ok"; commit b "accepted"; push bob b; expect_rc0 "accepted push"
  pushes_empty "after an accepted push" "$st"
  clone bob c; put c rh/x.md "no"; commit c "denied"; push bob c; expect_rcfail "denied push"
  pushes_empty "after a denied push" "$st"
  head -c 20971520 /dev/urandom >"$WORK/big.bin"
  { pkt_nul "$BASE $BASE refs/heads/main" " report-status"; printf '0000PACK'; cat "$WORK/big.bin"; } >"$WORK/cut.req"
  raw_get bob "/private/depot.git/info/refs?service=git-receive-pack"
  curl -s -o /dev/null -m 1 --limit-rate 2M -H "Authorization: Basic $(printf 'bob:bob' | base64)" \
    -H "Content-Type: application/x-git-receive-pack-request" --data-binary "@$WORK/cut.req" \
    "$GW/private/depot.git/git-receive-pack"
  sleep 2
  pushes_empty "after an interrupted push" "$st"
}
sc_T_PUSH_07() {
  local st="$WORK/state-p7" port pid
  rm -rf "$st"
  SEC_STATE="$st" sec_gateway p7 || { ko "p7 gateway"; return; }
  port="$(cat "$WORK/port-p7")"
  head -c 20971520 /dev/urandom >"$WORK/big.bin"
  { pkt_nul "$BASE $BASE refs/heads/main" " report-status"; printf '0000PACK'; cat "$WORK/big.bin"; } >"$WORK/cut.req"
  curl -s -o /dev/null -m 5 --limit-rate 1M -H "Authorization: Basic $(printf 'bob:bob' | base64)" \
    -H "Content-Type: application/x-git-receive-pack-request" --data-binary "@$WORK/cut.req" \
    "http://127.0.0.1:$port/private/depot.git/git-receive-pack" &
  pid=$!
  sleep 2
  mkdir -p "$st/pushes/simulated-leftover/objects"
  sec_stop p7 KILL
  wait "$pid" 2>/dev/null
  if [ -n "$(ls -A "$st/pushes" 2>/dev/null)" ]; then ok; else ko "no leftover before restart (non-significant test)"; fi
  SEC_STATE="$st" sec_gateway p7 || { ko "p7 restart"; return; }
  pushes_empty "after restart" "$st"
  sec_stop p7
}
sc_T_PUSH_08() {
  local port i accepted=0 limited=0
  sec_gateway rate GITACL_PUSHES_PER_MINUTE=6 || { ko "rate gateway"; return; }
  port="$(cat "$WORK/port-rate")"
  local url="http://127.0.0.1:$port/private/depot.git"
  clone bob b "$url"
  for i in $(seq 1 20); do
    put b "dev/rate-$i.md" "$i"; commit b "rate $i"; push bob b
    if [ "$RC" -eq 0 ]; then accepted=$((accepted + 1))
    else
      out_has "rate-limit" && limited=$((limited + 1))
      gi bob b fetch -q origin; fresh b
    fi
  done
  if [ "$accepted" -ge 1 ] && [ "$accepted" -le 6 ]; then ok; else ko "accepted pushes: $accepted (expected 1 to 6)"; fi
  if [ "$limited" -ge 14 ]; then ok; else ko "rate-limit refusals: $limited (expected >= 14)"; fi
  clone alice a "$url"; put a dev/alice-rate.md "a"; commit a "alice"; push alice a
  expect_rc0 "alice push while bob is rate-limited"
  if [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/ready")" = 200 ]; then ok; else ko "/ready during rate limit"; fi
  sec_stop rate
}
# Pre-flight requests (`Content-Length: 4`, `0000` body) only check access and never take a push
# permit (#81): while a member (alice) holds stalled pre-flight requests, another member's push
# passes. The held requests must have been admitted (no answer yet), not refused at once.
sc_T_PUSH_09() {
  local port pid answered _i
  sec_gateway preflight GITACL_MAX_CONCURRENT_PUSHES=1 || { ko "preflight gateway"; return; }
  port="$(cat "$WORK/port-preflight")"
  local url="http://127.0.0.1:$port/private/depot.git"
  rm -f "$WORK/preflight-answered"
  # Three pre-flight requests of alice whose 4-byte body never arrives (held 25 s, under the
  # 30 s idle limit). After 1.5 s, records how many already got an answer (expected: none).
  python3 - "$port" "$WORK/preflight-answered" <<'PY' &
import base64, select, socket, sys, time
auth = base64.b64encode(b"alice:alice").decode()
socks = []
for _ in range(3):
    s = socket.create_connection(("127.0.0.1", int(sys.argv[1])))
    s.sendall((
        "POST /private/depot.git/git-receive-pack HTTP/1.1\r\nHost: x\r\n"
        f"Authorization: Basic {auth}\r\n"
        "Content-Type: application/x-git-receive-pack-request\r\nContent-Length: 4\r\n\r\n"
    ).encode())
    socks.append(s)
time.sleep(1.5)
ready, _, _ = select.select(socks, [], [], 0)
with open(sys.argv[2], "w") as f:
    f.write(str(len(ready)))
time.sleep(23.5)
PY
  pid=$!
  # The count is written 1.5 s after the requests are sent, however slowly Python starts on a
  # busy runner; the requests are then still held for 23.5 s. A script that died leaves it missing.
  for _i in $(seq 1 100); do
    [ -s "$WORK/preflight-answered" ] && break
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.2
  done
  answered="$(cat "$WORK/preflight-answered" 2>/dev/null || echo missing)"
  if [ "$answered" = 0 ]; then ok; else ko "pre-flight requests answered before their body: $answered"; fi
  clone bob b "$url"
  put b dev/preflight.md "x"; commit b "preflight"; push bob b
  expect_rc0 "bob push while alice holds stalled pre-flight requests"
  kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null
  sec_stop preflight
}
