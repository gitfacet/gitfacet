#!/usr/bin/env bash
# main advances mid-operation: between ref advertisement (GET info/refs) and object request
# (POST git-upload-pack) of the same clone or fetch. A local relay (lib/pause-proxy.py) holds
# the object request while writing a commit upstream.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 12 "MUST HOLD" "main advances between advertisement and object request: operation succeeds with the advertised view, never beyond its commit's permissions"
env_ensure
reset_depot
SIG="$WORK/sig"; mkdir -p "$SIG"
# Relay hook command: signals it is waiting, then waits for the green light.
HOOK="touch '$SIG/go'; i=0; while [ ! -e '$SIG/done' ] && [ \$i -lt 600 ]; do sleep 0.1; i=\$((i+1)); done"

# relais: start a fresh relay (its hook fires once) before au_milieu.
relais() { rm -f "$SIG/go" "$SIG/done"; pause_proxy_start "$HOOK"; }
# au_milieu <git command…>: runs the operation through the relay; as soon as the object request
# arrives, pushes the commit prepared in $SEED_DIR upstream, then lets the request proceed.
# Sets RC, OUT, and MOVED (upstream HEAD after the write).
au_milieu() {
  local out="$WORK/au-milieu.out"
  ( "$@" >"$out" 2>&1; echo $? >"$out.rc" ) &
  local pid=$! i
  for i in $(seq 1 300); do [ -e "$SIG/go" ] && break; sleep 0.1; done
  if [ -e "$SIG/go" ]; then up_push "$SEED_DIR"; MOVED="$(up_git rev-parse main)"; else MOVED=""; fi
  touch "$SIG/done"
  wait "$pid"; RC="$(cat "$out.rc")"; OUT="$(cat "$out")"
  pause_proxy_stop
}

# rh_state <dir>: is rh/ in the fetched main? "unreadable" when git fails, never "absent".
rh_state() {
  local names
  names="$(git -C "$1" ls-tree --name-only origin/main)" || { echo "rh unreadable"; return; }
  if grep -qx rh <<<"$names"; then echo "rh present"; else echo "rh absent"; fi
}

# --- (a) claire clone; during this clone, commit S closes rh/ and adds a secret there.
H0="$(up_git rev-parse main)"
run git clone -q "$(gw_url claire)" "$WORK/ref0"     # claire's view at H0 for comparison
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-RH-PERMS'
write "$SEED_DIR/rh/layoffs.md" "Confidential plan MARQUEUR-SECRET-S"
reset_tick 20; S="$(det_commit "$SEED_DIR" "rh: restricted + plan MSG-CACHE-S" "Carole Petit")"
for v in 2 0; do
  # For the second variant, reset upstream to H0; the relay will re-push S.
  [ "$v" = 0 ] && up_git update-ref refs/heads/main "$H0"
  must "v$v: before operation, main is at H0" "$H0" "$(up_git rev-parse main)"
  d="$WORK/a-v$v"
  relais
  au_milieu git -c protocol.version=$v clone -q "$(pause_url claire)" "$d"
  must "v$v: main advanced to S during clone (between advertisement and upload-pack)" "$S" "$MOVED"
  must "v$v: clone succeeded" 0 "$RC"
  [ "$RC" != 0 ] && say "output: $(printf '%s' "$OUT" | tail -3 | tr '\n' ' ')"
  must "v$v: nothing from S received (content, path, message)" "" "$(list_markers "$d" 'MARQUEUR-SECRET-S|MSG-CACHE-S|layoffs')"
  must "v$v: received view == claire's view at H0 (the advertised one)" "$(git -C "$WORK/ref0" rev-parse HEAD)" \
    "$(git -C "$d" rev-parse HEAD 2>&1)"
  say "relay: $(tr '\n' ' ' <"$PAUSE_LOG" | sed -E 's/[0-9a-f]{40}/<id>/g' | cut -c1-260)"
  git -C "$d" remote set-url origin "$(gw_url claire)"
  run git -C "$d" fetch origin
  must "v$v: subsequent fetch: view at S (rh/ removed, forced update), still nothing from S" "rh absent|" \
    "$(rh_state "$d")|$(list_markers "$d" 'MARQUEUR-SECRET-S|MSG-CACHE-S|layoffs')"
done
must "log: claire object requests served at advertised commit H0 with H0 filter (ref clone, v2, v0)" "3" \
  "$(gw_logs | grep 'user=claire ' | grep 'rest=git-upload-pack' | grep "head=$H0" | grep 'commit=advertised' | grep -c 'filter=:/:exclude\[::rh/direction\]' || true)"

# --- (b) bob fetch (dev/ only); during this fetch, a commit modifies dev/: the fetch receives
# the advertised state, the next fetch receives the new commit.
run git clone -q "$(gw_url bob)" "$WORK/b"
write "$SEED_DIR/dev/choix-tech.md" "ADR v2 MARQUEUR-DEV-V2"
advance 30 "dev: v2" "Bob Leroy" >/dev/null
write "$SEED_DIR/dev/choix-tech.md" "ADR v3 MARQUEUR-DEV-V3"
reset_tick 31; det_commit "$SEED_DIR" "dev: v3" "Bob Leroy" >/dev/null
relais
git -C "$WORK/b" remote set-url origin "$(pause_url bob)"
au_milieu git -C "$WORK/b" fetch origin
must "(b) bob fetch while main advances: succeeded, receives advertised state (v2)" "0 ADR v2 MARQUEUR-DEV-V2" \
  "$RC $(git -C "$WORK/b" show origin/main:dev/choix-tech.md 2>&1)"
git -C "$WORK/b" remote set-url origin "$(gw_url bob)"
run git -C "$WORK/b" fetch origin
must "(b) next fetch: v3" "0 ADR v3 MARQUEUR-DEV-V3" "$RC $(git -C "$WORK/b" show origin/main:dev/choix-tech.md 2>&1)"
finish
