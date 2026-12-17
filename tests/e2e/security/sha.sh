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
  # Native FacetEngine alternates barrier is independent of external Git hardening flags.
  local commit tree blob abbrev
  commit="$(up_head)"; tree="$(up_tree rh/direction)"; blob="$(hidden_blob)"; abbrev="${blob:0:12}"
  for oid in "$commit" "$tree" "$blob" "$abbrev"; do
    raw_get bob "/private/depot.git/info/refs?$UPLOAD_Q"
    raw_want bob "$oid"
    want_refused "native alternates barrier: $oid"
  done
}
