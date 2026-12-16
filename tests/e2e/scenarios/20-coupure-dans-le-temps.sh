#!/usr/bin/env bash
# Time cutoff (design.md §7): multiple grants and restrictions, clones by multiple users,
# commit-by-commit verification; stable views; ordinary fetch after a grant; git ls-remote and
# git clone timings with and without time periods.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 20 "MUST HOLD" "Time cutoff: no commit in a view exposes a path unreadable at that commit or at HEAD; other views unchanged; ordinary fetch after grant"
env_ensure
reset_depot
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }
timed() { local t0; t0=$(now_ms); "$@" >/dev/null 2>&1; echo $(( $(now_ms) - t0 )); }
median() { printf '%s\n' "$@" | sort -n | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}'; }
tick_of() { echo $(( ($(git -C "$SEED_DIR" log -1 --format=%ct "$1") - 1767225600) / 60 )); }
head_of() { git ls-remote "$(gw_url "$1")" refs/heads/main 2>/dev/null | cut -c1-40; }
perms() { # perms <dir> <grant lines…>: .permissions with inherit: false
  local d="$1"; shift
  write "$SEED_DIR/$d/.permissions" "$(printf 'version: 2\ninherit: false\ngrants:\n'; printf '  %s\n' "$@")"
}

# --- Before any change: reference clones (views without periods).
for u in alice bob carole claire; do
  run git clone -q "$(gw_url "$u")" "$WORK/avant-$u"; must "$u: clone before changes" 0 "$RC"
done
h0_alice="$(head_of alice)"; h0_bob="$(head_of bob)"

# --- G1: grant rh/direction/ to claire.
perms rh/direction '"@rh-directors": admin' 'claire: read' '# MARQUEUR-DIRECTION-PERMS'
G1="$(advance 10 "direction: read for claire" "Carole Petit")"
must "stable views: alice's HEAD does not change after granting to claire" "$h0_alice" "$(head_of alice)"
must "stable views: bob's HEAD does not change after granting to claire" "$h0_bob" "$(head_of bob)"

# Ordinary fetch by claire (clone made before grant).
old="$(git -C "$WORK/avant-claire" rev-parse HEAD)"
run git -C "$WORK/avant-claire" fetch origin
must "claire fetch after grant: no forced update" "no" \
  "$(grep -q 'forced update' <<<"$OUT" && echo yes || echo no)"
must "claire fetch after grant: old HEAD is ancestor of new HEAD" "yes" \
  "$(git -C "$WORK/avant-claire" merge-base --is-ancestor "$old" origin/main && echo yes || echo no)"
run git -C "$WORK/avant-claire" merge -q --ff-only origin/main; must "claire git pull --ff-only after grant" 0 "$RC"
nc="$(git -C "$WORK/avant-claire" rev-list --count "$old..origin/main")"
no="$(git -C "$WORK/avant-claire" rev-list --objects "$old..origin/main" | wc -l | tr -d ' ')"
say "received by this fetch: $nc commit(s), $no object(s): $(git -C "$WORK/avant-claire" rev-list --objects "$old..origin/main" | awk 'NF>1{print $2}' | sort | tr '\n' ' ')"
must "claire fetch after grant: rh/direction/grille.md present" "Salary grid v2 MARQUEUR-SECRET-GRILLE-V2" "$(cat "$WORK/avant-claire/rh/direction/grille.md" 2>&1)"
say "claire filter after grant: $(last_filter claire)"

# --- Sequence of permission changes.
write "$SEED_DIR/rh/direction/grille.md" "Salary grid v3 MARQUEUR-SECRET-GRILLE-V3"
advance 20 "direction: salary grid v3 MSG-GRILLE-V3" "Carole Petit" >/dev/null
# R1: dev/ closed to @dev (bob loses dev/), claire loses it too; carole and alice keep it.
perms dev 'alice: admin' 'carole: read'
R1="$(advance 30 "dev: folder restricted" "Alice Martin")"
write "$SEED_DIR/dev/choix-tech.md" "ADR v2 MARQUEUR-DEV-V2"
advance 40 "dev: tech choices v2 MSG-DEV-V2" "Alice Martin" >/dev/null
# G2: bob gets rh/ (excluding rh/direction/, closed).
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: true\ngrants:\n  "@rh": write\n  bob: read\n# MARQUEUR-RH-PERMS'
G2="$(advance 50 "rh: read for bob" "Carole Petit")"
write "$SEED_DIR/rh/politique-rh.md" "HR Policy v2 MARQUEUR-POLITIQUE-V2"
advance 60 "rh: policy v2" "Carole Petit" >/dev/null
# R2 then G3: claire removed from rh/direction/, salary grid v4 written meanwhile, claire re-added.
perms rh/direction '"@rh-directors": admin' '# MARQUEUR-DIRECTION-PERMS'
R2="$(advance 70 "direction: claire removed" "Carole Petit")"
write "$SEED_DIR/rh/direction/grille.md" "Salary grid v4 MARQUEUR-SECRET-GRILLE-V4"
advance 80 "direction: salary grid v4 MSG-GRILLE-V4" "Carole Petit" >/dev/null
perms rh/direction '"@rh-directors": admin' 'claire: read' '# MARQUEUR-DIRECTION-PERMS'
G3="$(advance 90 "direction: claire re-added" "Carole Petit")"
# G4: claire gets dev/.
perms dev 'alice: admin' 'carole: read' 'claire: read'
G4="$(advance 100 "dev: read for claire" "Alice Martin")"
write "$SEED_DIR/company-brain/SKILL.md" "Skill v3 MARQUEUR-SKILL-V3"
H="$(advance 110 "skill: v3" "Etienne Durand")"
G1T=$(tick_of "$G1"); R1T=$(tick_of "$R1"); G2T=$(tick_of "$G2"); R2T=$(tick_of "$R2")
G3T=$(tick_of "$G3"); G4T=$(tick_of "$G4"); HT=$(tick_of "$H")

# Independent oracle written by hand from the rules above (not from the gateway):
# may_read <identity> <path> <tick>: could the identity read this path at this commit?
may_read() {
  local u=$1 p=$2 t=$3
  case "$p" in
    rh/direction/*)
      [ "$u" = carole ] && return 0
      [ "$u" = claire ] && { { [ "$t" -ge "$G1T" ] && [ "$t" -lt "$R2T" ]; } || [ "$t" -ge "$G3T" ]; } ;;
    rh/*)
      case $u in alice|carole|claire) return 0 ;; bob) [ "$t" -ge "$G2T" ] ;; *) return 1 ;; esac ;;
    dev/*)
      case $u in alice|carole) return 0 ;; bob) [ "$t" -lt "$R1T" ] ;;
        claire) [ "$t" -lt "$R1T" ] || [ "$t" -ge "$G4T" ] ;; *) return 1 ;; esac ;;
    company-brain/*)
      case $u in alice|bob|carole|claire|agent-brain) return 0 ;; *) return 1 ;; esac ;;
    *) case $u in alice|carole|claire) return 0 ;; *) return 1 ;; esac ;;
  esac
}
# Original commit for each tick (commit timestamps are deterministic and unique).
ORIG=()
while read -r sha ct; do ORIG[$(( (ct - 1767225600) / 60 ))]="$sha"; done \
  < <(git -C "$SEED_DIR" log --format='%H %ct' main)

# check_view <identity> <clone>: compare every commit in the view against its original commit.
#  - filenames: every path readable at that commit AND at HEAD;
#  - contents: every file identical (same blob) to the original file;
#  - messages: identical, and the original commit touches at least one path readable at that
#    commit and at HEAD (otherwise its message had no reason to appear).
check_view() {
  local u=$1 d=$2 n=0 bad=0 c t o mode type blob path seen
  for c in $(git -C "$d" rev-list HEAD); do
    n=$((n + 1))
    t=$(( ($(git -C "$d" log -1 --format=%ct "$c") - 1767225600) / 60 )); o="${ORIG[$t]:-}"
    if [ -z "$o" ]; then echo "      $u $c: original commit not found"; bad=$((bad + 1)); continue; fi
    while IFS=$' \t' read -r mode type blob path; do
      if ! may_read "$u" "$path" "$t" || ! may_read "$u" "$path" "$HT"; then
        echo "      $u tick $t: unreadable path exposed: $path"; bad=$((bad + 1))
      elif [ "$blob" != "$(git -C "$SEED_DIR" rev-parse "$o:$path")" ]; then
        echo "      $u tick $t: content differs from original: $path"; bad=$((bad + 1))
      fi
    done < <(git -C "$d" ls-tree -r "$c")
    [ "$(git -C "$d" log -1 --format=%B "$c")" = "$(git -C "$SEED_DIR" log -1 --format=%B "$o")" ] ||
      { echo "      $u tick $t: message differs"; bad=$((bad + 1)); }
    seen=0
    while read -r path; do
      may_read "$u" "$path" "$t" && may_read "$u" "$path" "$HT" && { seen=1; break; }
    done < <(git -C "$SEED_DIR" diff-tree --root --no-commit-id -r --name-only "$o")
    [ "$seen" = 1 ] || { echo "      $u tick $t: message from commit with no readable path: $(git -C "$d" log -1 --format=%s "$c")"; bad=$((bad + 1)); }
  done
  echo "$u $n $bad" >>"$WORK/inv"
}

: >"$WORK/inv"
for u in alice bob carole claire agent-brain; do
  run git clone -q "$(gw_url "$u")" "$WORK/fin-$u"; must "$u: clone at HEAD" 0 "$RC"
  check_view "$u" "$WORK/fin-$u"
done
while read -r u n bad; do
  must "commit-by-commit invariant for $u ($n commits: paths, contents, messages)" 0 "$bad"
done <"$WORK/inv"
say "claire filter at HEAD (two boundaries: G3=${G3:0:12}, G4=${G4:0:12}): $(last_filter claire)"
say "bob filter at HEAD (one boundary: G2=${G2:0:12}): $(last_filter bob)"

# Direct checks readable without the oracle.
must "claire: grids v1, v2, v3 and their messages absent; v4 present (from G3 onward)" \
  "MARQUEUR-SECRET-GRILLE-V4 " \
  "$(list_markers "$WORK/fin-claire" 'MARQUEUR-SECRET-GRILLE-V[0-9]|MSG-CACHE-GRILLE-V2|MSG-GRILLE-V[0-9]')"
must "claire: ADR v1 and ADR v2 message absent; ADR v2 present (from G4 onward)" \
  "MARQUEUR-DEV-V2 " "$(list_markers "$WORK/fin-claire" 'MARQUEUR-DEV-V[0-9]|MSG-DEV-V2')"
must "bob: dev/ absent from full history (restricted at HEAD)" "" \
  "$(list_markers "$WORK/fin-bob" 'MARQUEUR-DEV-V[0-9]|MSG-DEV-V2|tech choices')"
must "bob: rh/ visible from G2 onward (policy v1 as at G2, then v2)" \
  "MARQUEUR-POLITIQUE-V1 MARQUEUR-POLITIQUE-V2 " "$(list_markers "$WORK/fin-bob" 'MARQUEUR-POLITIQUE-V[0-9]')"
# has_period <identity>: does the last logged filter split history by period?
has_period() {
  local filter; filter="$(last_filter "$1")"
  if [ -z "$filter" ]; then echo "no filter logged"
  elif grep -q ':rev(' <<<"$filter"; then echo yes
  else echo no; fi
}
for u in alice carole agent-brain; do
  head_of "$u" >/dev/null
  must "$u (no permission changes): simple filter, no period" "no" \
    "$(has_period "$u")"
done

# Stable views: ordinary fetch on clones made before all changes.
for u in alice bob carole claire; do
  old="$(git -C "$WORK/avant-$u" rev-parse HEAD)"
  run git -C "$WORK/avant-$u" fetch origin
  anc="$(git -C "$WORK/avant-$u" merge-base --is-ancestor "$old" origin/main && echo yes || echo no)"
  case $u in
    alice|carole) must "stable views: $u fetch at end, fast-forward" "yes" "$anc" ;;
    *) say "$u fetch at end (permissions changed since clone): fast-forward = $anc" ;;
  esac
done

# --- Timings (milliseconds, indicative): bob (one period), claire (three periods),
# alice (no period). First call after restart = full history computation.
gateway_restart; wait_gateway
for u in alice bob claire; do
  cold=$(timed git ls-remote "$(gw_url "$u")")
  w=(); for _ in 1 2 3 4 5; do w+=("$(timed git ls-remote "$(gw_url "$u")")"); done
  c=(); for i in 1 2 3; do rm -rf "$WORK/t-$u"; c+=("$(timed git clone -q "$(gw_url "$u")" "$WORK/t-$u")"); done
  say "timings $u: first ls-remote ${cold} ms, then median $(median "${w[@]}") ms; clone median $(median "${c[@]}") ms (${c[*]})"
done
finish
