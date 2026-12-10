#!/usr/bin/env bash
# Cost of restricting a directory for existing clones: a directory open since the start
# of history becomes hidden; every former reader sees their history rewritten.
. "$(dirname "$0")/../lib/common.sh"
scenario 22 "OBSERVATION" "Restricting a directory present since the beginning on ~47 MiB / 250 commits: latency, bytes, realignment, and cleanup of existing clones (measurement only)"
env_ensure
josh_restart_clean   # headroom below 32-packfile limit (see scenario 19)

TIMEFORMAT='%R'   # seconds: order of magnitude on local machine, excluding network
ko() { echo "$(( $1 / 1024 )) KiB"; }
# Bulk repo: petit/ holds ~10% of content, gros/ ~90% (see seed_bulk).
new_upstream git s22
S="$WORK/s22"; seed_bulk "$S"
git -C "$S" push -q "$UPSTREAM/git/s22.git" main
size_of() { git -C "$S" rev-list --objects main | awk -v p="$1/" 'index($2,p)==1{print $1}' |
  git -C "$S" cat-file --batch-check='%(objectsize)' | awk '{s+=$1} END{print s+0}'; }
say "upstream repo: $(git -C "$S" rev-list --count main) commits, $(( $(pack_bytes "$S") / 1048576 )) MiB pack; petit/ content: $(( $(size_of petit) / 1048576 )) MiB, gros/: $(( $(size_of gros) / 1048576 )) MiB (1 MiB = 1,048,576 bytes)"

# Existing clone of full view (everything readable).
BASE="$WORK/base"
t_full="$( { time git clone -q "$(view_url s22 ':/')" "$BASE" >/dev/null 2>&1; } 2>&1 )"
old_head="$(git -C "$BASE" rev-parse HEAD)"
say "existing clone (full view :/): cloned in ${t_full}s, $(ko "$(pack_bytes "$BASE")"), $(git -C "$BASE" rev-list --count HEAD) commits"
copy() { rm -rf "$2"; cp -a "$BASE" "$2"; git -C "$2" remote set-url origin "$(view_url s22 "$1")"; }
timed_fetch() { # timed_fetch <repo> -> duration; git output in $WORK/fetch.out
  { time git -C "$1" fetch origin >"$WORK/fetch.out" 2>&1; } 2>&1; }

measure() { # measure <hidden dir> <label>
  local dir="$1" F=":exclude[::$1]" a="$WORK/$1-a" b="$WORK/$1-b" c="$WORK/$1-fresh" o0 b0 t1 t2 t3
  say "--- case $2: new filter $F"
  copy "$F" "$a"; copy "$F" "$b"
  o0="$(obj_count "$a")"; b0="$(pack_bytes "$a")"
  t1="$(timed_fetch "$a")"
  must "$dir: git fetch on existing clone = forced update" "forced update" \
    "$(grep -o 'forced update' "$WORK/fetch.out" | head -1)"
  must "$dir: directory absent from new view (HEAD tree and all reachable objects)" "0 0" \
    "$(git -C "$a" ls-tree --name-only origin/main | grep -cx "$dir") $(git -C "$a" rev-list --objects origin/main | awk 'NF>1{print $2}' | grep -c "^$dir/")"
  local objs=$(( $(obj_count "$a") - o0 )) bytes=$(( $(pack_bytes "$a") - b0 ))
  t2="$(timed_fetch "$b")"
  t3="$( { time git clone -q "$(view_url s22 "$F")" "$c" >/dev/null 2>&1; } 2>&1 )"
  local gone new total common
  gone="$(git -C "$a" rev-list --count "$old_head" --not origin/main)"
  new="$(git -C "$a" rev-list --count origin/main --not "$old_head")"
  total="$(git -C "$a" rev-list --count origin/main)"
  common="$(git -C "$a" merge-base "$old_head" origin/main 2>/dev/null | xargs -I{} git -C "$a" log -1 --format=%s {} 2>/dev/null)"
  say "fetch existing clone, view never computed by josh: ${t1}s, ${objs} objects, $(ko "$bytes")"
  say "fetch another clone, warm josh                   : ${t2}s"
  say "fresh clone of new view (warm josh)              : ${t3}s, $(obj_count "$c") objects, $(ko "$(pack_bytes "$c")")"
  say "commit IDs: ${new} of ${total} commits got new IDs, ${gone} old ones disappeared; last common commit: ${common:-none}"
  ROW="$(printf '%-6s | %6ss | %6ss | %5s obj, %-9s | %6ss, %-9s | %3s/%-3s' "$dir" "$t1" "$t2" "$objs" "$(ko "$bytes")" "$t3" "$(ko "$(pack_bytes "$c")")" "$new" "$total")"
  # Disk space: old content stays until the clone is pruned.
  git -C "$a" reset -q --hard origin/main
  local p0 p1; p0="$(pack_bytes "$a")"
  git -C "$a" reflog expire --expire=now --all; git -C "$a" gc -q --prune=now
  p1="$(pack_bytes "$a")"
  say "clone disk usage: $(ko "$p0") after reset --hard, $(ko "$p1") after reflog expire + gc --prune=now; dir still on disk before cleanup: $([ "$p0" -gt "$p1" ] && echo yes || echo no)"
  DISK="$(ko "$p0") -> $(ko "$p1")"
  obs "$dir: hidden content still present after fetch + reset --hard, removed by reflog expire + gc --prune=now" \
    "present then removed" "$([ "$(git -C "$b" cat-file -e "$old_head:$dir" 2>/dev/null; echo $?)" = 0 ] && echo present || echo absent) then $(git -C "$a" cat-file -e "$old_head" 2>/dev/null && echo "still there" || echo removed)"
}

measure petit "small share (~10%)"; ROW_P="$ROW"; DISK_P="$DISK"
measure gros "large share (~90%)"; ROW_G="$ROW"; DISK_G="$DISK"
say ""
say "dir    | cold fetch | warm fetch | fetched data         | fresh clone         | new IDs"
say "$ROW_P"
say "$ROW_G"
say "clone disk (before -> after cleanup): petit $DISK_P; gros $DISK_G"

# ======================= Realigning an existing clone =======================
F=':exclude[::petit]'
# (1) Without local commits.
R1="$WORK/r1"; copy "$F" "$R1"
git -C "$R1" fetch -q origin; git -C "$R1" reset -q --hard origin/main
obs "(1) no local commits: git fetch then git reset --hard origin/main" "aligned, clean tree" \
  "$([ "$(git -C "$R1" rev-parse HEAD)" = "$(git -C "$R1" rev-parse origin/main)" ] && echo aligned || echo "not aligned"), $([ -z "$(git -C "$R1" status --porcelain)" ] && echo "clean tree" || echo "dirty tree")"

# (2) Unpushed local commit touching a file that stayed visible.
R2="$WORK/r2"; copy ':/' "$R2"
write "$R2/company-brain/SKILL.md" "Unpushed local skill MARQUEUR-LOCAL-VISIBLE"
reset_tick 400; client_commit "$R2" "bob: local skill" "Bob Leroy" >/dev/null
git -C "$R2" remote set-url origin "$(view_url s22 "$F")"
run git -C "$R2" pull --rebase origin main
obs "(2) local commit on a visible file: git pull --rebase" \
  "ok: 1 commit replayed onto new view, petit/ absent" \
  "$([ "$RC" = 0 ] && echo ok || echo "fail ($RC)"): $(git -C "$R2" rev-list --count origin/main..HEAD) commit replayed onto new view, $(git -C "$R2" ls-tree --name-only HEAD | grep -qx petit && echo "petit/ PRESENT" || echo "petit/ absent")"
say "evidence: $(grep1 'Successfully rebased|CONFLICT|fatal' | sed 's/.*Successfully/Successfully/')"
before="$(up_git git s22 rev-parse main)"
run git -C "$R2" push origin HEAD:main
git -C "$R2" fetch -q origin
obs "(2) push after pull --rebase: accepted, only company-brain/SKILL.md changed upstream, no divergence" \
  "0 company-brain/SKILL.md aligned" \
  "$RC $(up_git git s22 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//') $([ "$(git -C "$R2" rev-parse HEAD)" = "$(git -C "$R2" rev-parse origin/main)" ] && echo aligned || echo diverged)"
# Variant: plain git pull, then manual fallback.
R2b="$WORK/r2b"; copy ':/' "$R2b"
write "$R2b/notes/bob-2b.md" "Local note 2b"
reset_tick 401; client_commit "$R2b" "bob: local note 2b" "Bob Leroy" >/dev/null
git -C "$R2b" remote set-url origin "$(view_url s22 "$F")"
run git -C "$R2b" pull origin main
obs "(2b) same case, plain git pull without pull.rebase setting" "rejected (Need to specify how to reconcile divergent branches)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Need to specify how to reconcile divergent branches' && echo "rejected (Need to specify how to reconcile divergent branches)" || echo "code $RC: $(grep1 'fatal|Merge|Fast' | cut -c1-80)")"
# With pull.rebase=true (recommended by docs/protocol.md), plain git pull rebases:
# behaves like git pull --rebase. Tested on a separate copy.
R2c="$WORK/r2c"; rm -rf "$R2c"; cp -a "$R2b" "$R2c"
run git -C "$R2c" -c pull.rebase=true pull origin main
obs "(2c) same case, plain git pull with pull.rebase true" "ok: 1 commit replayed" \
  "$([ "$RC" = 0 ] && echo ok || echo "fail ($RC)"): $(git -C "$R2c" rev-list --count origin/main..HEAD) commit replayed"
run git -C "$R2b" pull --no-rebase origin main
obs "(2b) git pull --no-rebase (merge)" "rejected (refusing to merge unrelated histories)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'refusing to merge unrelated histories' && echo "rejected (refusing to merge unrelated histories)" || echo "code $RC: $(grep1 'fatal|Merge' | cut -c1-80)")"
run git -C "$R2b" rebase --onto origin/main "$old_head" main
obs "(2b) fallback without pull --rebase: git rebase --onto origin/main <old remote HEAD> main" "ok: 1 commit replayed" \
  "$([ "$RC" = 0 ] && echo ok || echo "fail ($RC)"): $(git -C "$R2b" rev-list --count origin/main..HEAD) commit replayed"

# (3) Local commit touching the newly hidden directory.
R3="$WORK/r3"; copy ':/' "$R3"
write "$R3/petit/f1.bin" "local edit MARQUEUR-LOCAL-CACHE"
write "$R3/notes/bob-3.md" "Local note 3"
reset_tick 402; client_commit "$R3" "bob: petit and note" "Bob Leroy" >/dev/null
git -C "$R3" remote set-url origin "$(view_url s22 "$F")"
run git -C "$R3" pull --rebase origin main
OUT="$(printf '%s' "$OUT" | tr '\r' '\n')"
obs "(3) local commit touching hidden dir: git pull --rebase" \
  "fail: modify/delete conflict on petit/f1.bin (only conflict)" \
  "$([ "$RC" != 0 ] && echo "fail: " || echo "ok: ")$(printf '%s' "$OUT" | grep 'CONFLICT' | sed 's/CONFLICT (modify\/delete): \([^ ]*\).*/modify\/delete conflict on \1/' | tr '\n' ';' | sed 's/;$//')$(printf '%s' "$OUT" | grep -c CONFLICT | awk '$1==1{print " (only conflict)"}')"
say "evidence: $(grep1 'CONFLICT' | cut -c1-110)"
# Recommended recovery: save commit as patch, abort rebase, reset, then replay only visible part.
git -C "$R3" rebase --abort >/dev/null 2>&1
git -C "$R3" format-patch -q --binary -1 -o "$WORK/patches" HEAD >/dev/null
git -C "$R3" reset -q --hard origin/main
run git -C "$R3" apply --index --exclude='petit/*' "$WORK"/patches/*.patch
obs "(3) format-patch -1, rebase --abort, reset --hard origin/main, apply --index --exclude='petit/*': visible part recovered" \
  "0 notes/bob-3.md" "$RC $(git -C "$R3" diff --cached --name-only | tr '\n' ' ' | sed 's/ $//')"
reset_tick 403; client_commit "$R3" "bob: local note 3 (visible part)" "Bob Leroy" >/dev/null
before="$(up_git git s22 rev-parse main)"; petit_before="$(up_git git s22 rev-parse main:petit)"
run git -C "$R3" push origin HEAD:main
obs "(3) then commit and push: only notes/bob-3.md changed upstream, petit/ intact" \
  "0 notes/bob-3.md $petit_before" \
  "$RC $(up_git git s22 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//') $(up_git git s22 rev-parse main:petit)"
finish
