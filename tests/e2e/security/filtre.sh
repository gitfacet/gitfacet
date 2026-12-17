# shellcheck shell=bash
# FILTRE block — facet-engine filter injection via permission files (remediation-plan.md § 8.4).

IDENTITIES="alice bob carole claire julien antoine etienne prestataire"

# refused_code <label> <code>: client refusal with given code, upstream unchanged.
refused_code() {
  expect_rcfail "$1"
  expect_out "$1" ": $2"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$1: upstream HEAD modified"; fi
}
# all_announce_200: T-FILTRE-04, every identity receives its advertisement.
all_announce_200() {
  local u c
  for u in $IDENTITIES; do
    c="$(http_code "$u" "/private/depot.git/info/refs?$UPLOAD_Q")"
    if [ "$c" = 200 ]; then ok; else ko "$u advertisement: $c (expected 200)"; fi
  done
}

sc_T_FILTRE_01() {
  local p
  for p in 'bob]:/' 'x,::rh/'; do
    clone alice a; put a dev/.permissions "version: 2
inherit: true
grants:
  \"@dev\": write
  alice: admin
  \"$p\": read"
    commit a "principal $p"; push alice a
    refused_code "principal '$p'" format
  done
  all_announce_200
}
sc_T_FILTRE_02() {
  local d
  for d in 'dev/a]:[::rh' 'dev/tbd space'; do
    clone alice a; put a "$d/.permissions" $'version: 2\ninherit: true\ngrants:\n  bob: read'
    commit a "folder $d"; push alice a
    refused_code "folder '$d'" format
  done
  clone bob b; expect_rc0 "clone bob after refusals"
  all_announce_200
}
sc_T_FILTRE_03() {
  clone alice a
  put a "dev/name with space.md" "space"; commit a "file with space"
  put a dev/closed/.permissions $'version: 2\ninherit: false\ngrants:\n  alice: admin'
  commit a "closed folder"; push alice a
  if [ "$RC" -ne 0 ]; then ko "first push refused" "$OUT"; return; fi
  BASE="$(up_head)"
  git -C "$(D a)" mv "dev/name with space.md" "dev/closed/name with space.md"
  commit_index a "move into closed folder"; push alice a
  if [ "$RC" -ne 0 ]; then
    expect_out "move refused" ": format"
  else
    local u
    for u in bob claire julien; do clone "$u" "x-$u"; expect_rc0 "clone $u after move"; done
  fi
  all_announce_200
}
sc_T_FILTRE_04() { all_announce_200; }
