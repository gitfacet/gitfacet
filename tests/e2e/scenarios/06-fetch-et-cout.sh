#!/usr/bin/env bash
# A no-op fetch downloads nothing; cost of first pass through the gateway
# (small repo and large repo).
. "$(dirname "$0")/../lib/e2e.sh"
scenario 06 "MUST HOLD + OBS" "No-op fetch: nothing downloaded (including after a hidden commit); first-pass cost measured"
env_ensure
reset_depot
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }
timed() { local t0; t0=$(now_ms); "$@" >/dev/null 2>&1; echo $(( $(now_ms) - t0 )); }
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"

run git clone -q "$(gw_url alice)" "$WORK/a"; must "alice: clone" 0 "$RC"
b0="$(pack_bytes "$WORK/a")"; o0="$(obj_count "$WORK/a")"
run git -C "$WORK/a" fetch origin
must "fetch right after clone: empty output, zero objects received" "|$o0|$b0" "$OUT|$(obj_count "$WORK/a")|$(pack_bytes "$WORK/a")"
run git -C "$WORK/a" -c protocol.version=0 fetch origin
must "second fetch, protocol v0: nothing received" "|$o0" "$OUT|$(obj_count "$WORK/a")"
write "$SEED_DIR/rh/direction/grille.md" "Salary grid v3 MARQUEUR-SECRET-GRILLE-V3"
advance 20 "direction: salary grid v3 MSG-CACHE-GRILLE-V3" "Carole Petit" >/dev/null
run git -C "$WORK/a" fetch origin
must "upstream commit in folder hidden from alice: her fetch receives nothing" "|$o0" "$OUT|$(obj_count "$WORK/a")"

# --- First-pass cost, small repo (durations in milliseconds, indicative).
gateway_restart; wait_gateway
# median <values…>
median() { printf '%s\n' "$@" | sort -n | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}'; }
d_cold=$(timed git ls-remote "$(gw_url alice)")
w=(); for _ in 1 2 3 4 5 6 7; do w+=("$(timed git ls-remote "$(gw_url alice)")"); done
d_warm="$(median "${w[@]}")"
r=(); for i in 1 2 3 4 5; do
  write "$SEED_DIR/dev/measure.md" "measure $i"; advance $((60 + i)) "dev: measure $i" "Bob Leroy" >/dev/null
  r+=("$(timed git ls-remote "$(gw_url alice)")")
done
d_reload="$(median "${r[@]}")"
say "small repo, git ls-remote: first after startup ${d_cold} ms; same HEAD (cached rules) median ${d_warm} ms (${w[*]}); new HEAD (rules reloaded) median ${d_reload} ms (${r[*]})"
d_clone=$(timed git clone -q "$(gw_url bob)" "$WORK/b1")
d_clone2=$(timed git clone -q "$(gw_url bob)" "$WORK/b2")
say "small repo, bob clone: first ${d_clone} ms; second ${d_clone2} ms"

# --- Large repo: 250 commits, ~50 MB, rules added on last commit.
new_depot
rm -rf "$WORK/bulk"; seed_bulk "$WORK/bulk"
cp -R "$SEED_DIR/.org" "$WORK/bulk/.org"; cp "$SEED_DIR/.permissions" "$WORK/bulk/.permissions"
# etienne, the repository admin, is also the local admin of gros/ (a closed folder needs one): his
# clone stays the full one.
write "$WORK/bulk/gros/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh": read\n  etienne: admin'
reset_tick 900; det_commit "$WORK/bulk" "rules" "Etienne Durand" >/dev/null
up_push "$WORK/bulk"
gateway_restart; wait_gateway
d_bc=$(timed git clone -q "$(gw_url alice)" "$WORK/g1")
must "large repo: alice does not receive gros/ (restricted to @rh)" "" "$(files_of "$WORK/g1" | tr ' ' '\n' | grep '^gros/' | grep -v '.permissions' | head -1)"
d_bc2=$(timed git clone -q "$(gw_url alice)" "$WORK/g2")
gb="$(pack_bytes "$WORK/g2")"
run git -C "$WORK/g2" fetch origin
must "large repo: no-op fetch receives nothing" "|$gb" "$OUT|$(pack_bytes "$WORK/g2")"
d_e1=$(timed git clone -q "$(gw_url etienne)" "$WORK/e1")
say "large repo: alice clone (without gros/) first ${d_bc} ms, second ${d_bc2} ms, $gb bytes; full etienne clone ${d_e1} ms, $(pack_bytes "$WORK/e1") bytes"
obs "gateway per-request overhead (cached rules) under 200 ms" "yes" "$([ "$d_warm" -lt 200 ] && echo yes || echo "no (${d_warm} ms)")"
finish
