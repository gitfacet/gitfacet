#!/usr/bin/env bash
# Everyday git operations through the gateway over protocol v2 (git default) and v0:
# ls-remote, clone, shallow clone, fetch after a new commit, pull, gzip-compressed request.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 11 "MUST HOLD" "Protocols v2 and v0: ls-remote, clone, clone --depth 1, fetch after commit, pull, gzip request; main only, exact view"
env_ensure
reset_depot
VUE_ALICE=".org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .org/users.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/politique-rh.md"
CACHE='MARQUEUR-SECRET|MARQUEUR-DIRECTION-PERMS|MSG-CACHE'
refs_of() { git -C "$1" for-each-ref --format='%(refname)' | tr '\n' ' ' | sed 's/ $//'; }

for v in 2 0; do
  g() { git -c protocol.version=$v "$@"; }
  P="v$v"
  # ls-remote: symbolic HEAD -> main, plus main.
  must "$P ls-remote --symref" "ref: refs/heads/main HEAD|HEAD|refs/heads/main" \
    "$(g ls-remote --symref "$(gw_url alice)" | awk -F'\t' '$1 ~ /^ref:/ { print $1 " " $2; next } { print $2 }' | tr '\n' '|' | sed 's/|$//')"
  # Full clone.
  d="$WORK/$P-clone"; run g clone -q "$(gw_url alice)" "$d"
  must "$P clone: succeeded, main checked out, exact view" "0 main $VUE_ALICE" \
    "$RC $(git -C "$d" rev-parse --abbrev-ref HEAD 2>&1) $(files_of "$d")"
  must "$P clone: received refs == main only" "refs/heads/main refs/remotes/origin/HEAD refs/remotes/origin/main" "$(refs_of "$d")"
  must "$P clone: no hidden objects" "" "$(list_markers "$d" "$CACHE")"
  # Shallow clone.
  s="$WORK/$P-shallow"; run g clone -q --depth 1 "$(gw_url alice)" "$s"
  must "$P clone --depth 1: succeeded, single commit, same HEAD as full clone" "0 1 $(git -C "$d" rev-parse HEAD)" \
    "$RC $(git -C "$s" rev-list --count HEAD 2>&1) $(git -C "$s" rev-parse HEAD 2>&1)"
  # New visible commit, then fetch and pull.
  write "$SEED_DIR/dev/choix-tech.md" "ADR $P MARQUEUR-DEV-$P"
  advance $((40 + v)) "dev: ADR $P" "Bob Leroy" >/dev/null
  run g -C "$d" fetch origin
  must "$P fetch after visible commit: origin/main advances by one commit" "0 1" \
    "$RC $(git -C "$d" rev-list --count HEAD..origin/main 2>&1)"
  run g -C "$s" fetch --depth 1 origin
  must "$P fetch --depth 1 on shallow clone" "0 ADR $P MARQUEUR-DEV-$P" "$RC $(git -C "$s" show origin/main:dev/choix-tech.md 2>&1)"
  run g -C "$d" pull -q --ff-only
  must "$P pull --ff-only: new commit content, nothing hidden" "0 ADR $P MARQUEUR-DEV-$P|" \
    "$RC $(cat "$d/dev/choix-tech.md" 2>&1)|$(list_markers "$d" "$CACHE")"
  must "$P after fetch and pull: still main only" "refs/heads/main refs/remotes/origin/HEAD refs/remotes/origin/main" "$(refs_of "$d")"
done

# Gzip-compressed object request (Content-Encoding: gzip): git compresses requests > 1 KiB.
# 60 unpushed local commits produce enough "have" lines.
d="$WORK/v2-clone"
git -C "$d" checkout -q -b local
for i in $(seq 1 60); do git -C "$d" commit -q --allow-empty -m "local $i"; done
git -C "$d" checkout -q main
write "$SEED_DIR/dev/choix-tech.md" "ADR gzip MARQUEUR-DEV-GZIP"
advance 50 "dev: ADR gzip" "Bob Leroy" >/dev/null
OUT="$(GIT_TRACE_CURL=1 GIT_TRACE_CURL_NO_DATA=1 git -C "$d" fetch origin 2>&1)"; RC=$?
must "fetch with compressed request: succeeded, new commit received" "0 ADR gzip MARQUEUR-DEV-GZIP" \
  "$RC $(git -C "$d" show origin/main:dev/choix-tech.md 2>&1)"
must "object request was sent gzip-compressed (Content-Encoding: gzip)" "yes" \
  "$(printf '%s\n' "$OUT" | grep -qi 'Send header: Content-Encoding: gzip' && echo yes || echo no)"
finish
