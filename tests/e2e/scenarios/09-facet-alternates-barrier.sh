#!/usr/bin/env bash
# Native FacetEngine alternates barrier. Hidden commits, trees, blobs and abbreviated object IDs
# must all be rejected through both the Git client and a raw upload-pack request.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 09 "MUST HOLD" "FacetEngine refuses hidden objects through every alternates request path"
env_ensure
reset_depot

clone alice visible; must "alice clone" 0 "$RC"
hidden_commit="$(up_git rev-parse main)"
hidden_tree="$(up_git rev-parse main:rh/direction)"
hidden_blob="$(up_git rev-parse main:rh/direction/grille-salaires.md)"
hidden_abbrev="${hidden_blob:0:12}"

refused_fetch() {
  local label="$1" oid="$2"
  run git -C "$WORK/visible" fetch -q origin "$oid"
  must "$label" refused "$([ "$RC" -ne 0 ] && echo refused || echo obtained)"
  must "$label leaked object" absent \
    "$(git -C "$WORK/visible" cat-file -e "$oid" 2>/dev/null && echo present || echo absent)"
}
refused_fetch "hidden commit via git fetch" "$hidden_commit"
refused_fetch "hidden tree via git fetch" "$hidden_tree"
refused_fetch "hidden blob via git fetch" "$hidden_blob"
refused_fetch "abbreviated blob via git fetch" "$hidden_abbrev"

raw_want() {
  local oid="$1" req="$WORK/raw-want-$oid.req" body="$WORK/raw-want-$oid.body"
  local line="want $oid multi_ack side-band-64k"$'\n'
  { printf '%04x%s' $((4 + ${#line})) "$line"; printf '0000'; printf '0009done\n'; } >"$req"
  curl -sS -m 30 -u "alice:$(token_for alice)" \
    -H 'Content-Type: application/x-git-upload-pack-request' \
    --data-binary "@$req" -o "$body" -w '%{http_code}' \
    "$GATEWAY/private/depot.git/git-upload-pack"
  printf '\n'
  must "raw upload-pack $oid has no pack" "" "$(grep -a 'PACK' "$body" || true)"
  must "raw upload-pack $oid has no hidden marker" "" \
    "$(grep -a 'MARQUEUR-SECRET-GRILLE' "$body" || true)"
}
for oid in "$hidden_commit" "$hidden_tree" "$hidden_blob" "$hidden_abbrev"; do raw_want "$oid"; done
finish
