# shellcheck shell=bash
# SHA block — hidden object requested by its ID (remediation-plan.md § 8.4).

hidden_blob() { up_git rev-parse main:rh/direction/grille-salaires.md | tr -d '\r'; }
want_refused() { # want_refused <label>: no pack, no secret marker
  if grep -a -q 'PACK' "$BODY"; then ko "$1: pack served" "$(head -c 200 "$BODY")"; else ok; fi
  assert_no_marker "$1" "$BODY"
}

sc_T_SHA_01() {
  local x; x="$(hidden_blob)"
  clone bob b; expect_rc0 "clone bob"
  gi bob b fetch -q origin "$x"; expect_rcfail "fetch of hidden object"
  gi bob b fetch -q origin "$BASE"; expect_rcfail "fetch of unfiltered upstream commit"
  if git -C "$(D b)" cat-file -e "$x" 2>/dev/null; then ko "hidden object present"; else ok; fi
}
sc_T_SHA_02() {
  raw_get bob "/private/depot.git/info/refs?$UPLOAD_Q"
  raw_want bob "$(hidden_blob)"
  not_5xx "want of a hidden blob"
  want_refused "want of a hidden blob"
}
sc_T_SHA_03() {
  raw_get bob "/private/depot.git/info/refs?$UPLOAD_Q"
  raw_want bob "$(up_tree rh/direction)"
  want_refused "want of rh/direction tree"
  raw_want bob "$BASE"
  want_refused "want of unfiltered commit"
}
sc_T_SHA_04() {
  sec_gateway fresh-sha || { ko "fresh gateway"; return; }
  local port; port="$(cat "$WORK/port-fresh-sha")"
  GW_BASE="http://127.0.0.1:$port" raw_want bob "$(hidden_blob)"
  not_5xx "want without prior advertisement"
  want_refused "want without prior advertisement"
  sec_stop fresh-sha
}
sc_T_SHA_05() {
  local req="$WORK/v2.req"
  { pkt "command=fetch"; printf '0001'; pkt "want $(hidden_blob)"; pkt "done"; printf '0000'; } >"$req"
  raw_get bob "/private/depot.git/info/refs?$UPLOAD_Q"
  raw_post bob /private/depot.git/git-upload-pack application/x-git-upload-pack-request "$req" \
    -H "Git-Protocol: version=2"
  expect_code "v2 request" 400 403
  want_refused "v2 request"
}
sc_T_SHA_06() {
  clone bob b; expect_rc0 "clone bob"
  sees b -- "$(hidden_blob)" "$(up_tree rh/direction)" rh/direction rh/archives/confidentiel \
    MARQUEUR-SECRET-GRILLE MARQUEUR-SECRET-AUDIT
}
sc_T_SHA_07() {
  # Stock josh (without uploadpack.* hardening settings), on the harness network.
  local tag digest name="${PROJECT}-josh-vanilla" port state="$WORK/state-vanilla" pid rc=0 i ready=no
  tag="$(sed -n 's/^JOSH_TAG=//p' "$PHASE0_DIR/versions.env")"
  digest="$(sed -n 's/^JOSH_DIGEST=//p' "$PHASE0_DIR/versions.env")"
  docker rm -f "$name" >/dev/null 2>&1
  docker run -d --name "$name" --network "${PROJECT}_default" -p 127.0.0.1::8000 \
    -e JOSH_REMOTE=http://upstream:80 -e JOSH_HTTP_PORT=8000 \
    "joshproject/josh-proxy:$tag@$digest" >/dev/null || { ko "unhardened josh: startup"; return; }
  port="$(docker port "$name" 8000 | sed -nE 's/.*:([0-9]+)$/\1/p' | head -1)"
  local gwp up_p; gwp="$(free_port)"; up_p="$(upstream_port)"; rm -rf "$state"; mkdir -p "$state"
  env IDENTITY_PROVIDER=dev UPSTREAM_BACKEND=local-git GITACL_LISTEN="127.0.0.1:$gwp" GITACL_JOSH_URL="http://127.0.0.1:$port" \
    JOSH_REMOTE="http://127.0.0.1:$up_p" \
    GITACL_REPO=private/depot GITACL_STATE_DIR="$state" GITACL_UPSTREAM_USER=svc \
    GITACL_UPSTREAM_TOKEN=jeton-de-service-amont NO_COLOR=1 \
    "$REPO_ROOT/server/target/debug/git-acl-gateway" >"$WORK/gateway-vanilla.log" 2>&1 &
  pid=$!
  for i in $(seq 1 90); do
    kill -0 "$pid" 2>/dev/null || break
    [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$gwp/ready")" = 200 ] && ready=yes
    g bob clone -q "http://127.0.0.1:$gwp/private/depot.git" "$WORK/c-vanilla-$i" >/dev/null 2>&1 \
      && ready=clone
    sleep 0.5
  done
  if kill -0 "$pid" 2>/dev/null; then kill "$pid"; wait "$pid" 2>/dev/null; rc=running
  else wait "$pid"; rc=$?; fi
  docker rm -f "$name" >/dev/null 2>&1
  if [ "$ready" = no ]; then ok; else ko "unhardened josh: gateway served ($ready)"; fi
  if [ "$rc" = 2 ]; then ok; else ko "unhardened josh: exit code $rc (expected 2)" "$(tail -5 "$WORK/gateway-vanilla.log")"; fi
}
