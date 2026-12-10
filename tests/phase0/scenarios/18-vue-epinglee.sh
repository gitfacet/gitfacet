#!/usr/bin/env bash
# View pinned to a specific upstream commit (@<id> URL form), push guard, and behavior
# when upstream advances between read and write.
. "$(dirname "$0")/../lib/common.sh"
scenario 18 "MUST HOLD + OBS" "View pinned by ...git@<upstream commit><filter>.git; pinned push fails if upstream moved; -o force rewrites upstream"
env_ensure
josh_restart_clean   # headroom below 32-packfile limit (see scenario 19)

F=':exclude[::rh/private/]'
pin_url() { echo "$JOSH/git/$1.git@$2$(enc_filter "$F").git"; }   # pin_url <repo> <full upstream commit>
advance() { # advance <repo> <tick> <file> <content> <message>: commit pushed directly upstream
  reset_tick "$2"; write "$SEED_DIR/$3" "$4"
  det_commit "$SEED_DIR" "$5" "Etienne Durand"
  git -C "$SEED_DIR" push -q "$UPSTREAM/git/$1.git" main
}
say "view: $F; pinned URL: .../<repo>.git@<40-char upstream commit><filter>.git"

# --- (a) View pinned to H1 while upstream is at H2.
setup_standard_upstream s18a
H1="$C8"
git clone -q "$(view_url s18a "$F")" "$WORK/ref"; V1="$(git -C "$WORK/ref" rev-parse HEAD)"
H2="$(advance s18a 20 dev/choix-tech.md "ADR v3 MARQUEUR-H2" "dev: v3 (H2)")"
run git clone -q "$(pin_url s18a "$H1")" "$WORK/pin"
must "(a) clone of view pinned to H1 while upstream is at H2" 0 "$RC"
must "(a) served HEAD = view of H1 (same ID as a clone made when upstream was at H1)" "$V1" \
  "$(git -C "$WORK/pin" rev-parse HEAD 2>&1)"
must "(a) nothing from H2 in pinned view" "" "$(list_markers "$WORK/pin" 'MARQUEUR-H2')"
obs "(a) refs advertised by pinned view" "HEAD refs/heads/_$H1" \
  "$(git ls-remote "$(pin_url s18a "$H1")" | awk '{print $2}' | tr '\n' ' ' | sed 's/ $//')"
run git ls-remote "$(pin_url s18a "${H1:0:12}")"
obs "(a) abbreviated commit ID" "rejected (HTTP 400, Invalid head ref)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Invalid head ref' && echo "rejected (HTTP 400, Invalid head ref)" || echo "code $RC")"
run git ls-remote "$(pin_url s18a 0123456789012345678901234567890123456789)"
obs "(a) unknown commit ID upstream" "rejected (HTTP 500, not our ref)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'not our ref' && echo "rejected (HTTP 500, not our ref)" || echo "code $RC")"

# --- (b) Push via pinned URL: "upstream is still at H" guard.
setup_standard_upstream s18b
git clone -q "$(pin_url s18b "$C8")" "$WORK/b1"
write "$WORK/b1/rh/politique-rh.md" "Policy v2 by Carole"
reset_tick 100; client_commit "$WORK/b1" "carole: policy v2" "Carole Petit" >/dev/null
run git -C "$WORK/b1" push origin HEAD:refs/heads/main
must "(b) push pinned to H, upstream still at H: accepted, stacked on H" "0 $C8" "$RC $(up_git git s18b rev-parse main~1)"
H2="$(up_git git s18b rev-parse main)"

git clone -q "$(pin_url s18b "$H2")" "$WORK/b2"
git -C "$SEED_DIR" pull -q "$UPSTREAM/git/s18b.git" main
H3="$(advance s18b 30 dev/choix-tech.md "Visible ADR v3" "dev: visible v3 (H3)")"
write "$WORK/b2/rh/politique-rh.md" "Policy v3 by Carole"
reset_tick 101; client_commit "$WORK/b2" "carole: policy v3" "Carole Petit" >/dev/null
run git -C "$WORK/b2" push origin HEAD:refs/heads/main
must "(b) push pinned to H2, upstream moved to H3 (visible commit): denied, upstream unchanged" "denied $H3" \
  "$([ "$RC" != 0 ] && echo denied || echo accepted) $(up_git git s18b rev-parse main)"
say "evidence: $(grep1 'non-fast-forward')"

git clone -q "$(pin_url s18b "$H3")" "$WORK/b3"
H4="$(advance s18b 40 rh/private/notes.md "Notes v2 MARQUEUR-H4-CACHE" "rh: private notes v2 (H4, hidden)")"
write "$WORK/b3/rh/politique-rh.md" "Policy v4 by Carole"
reset_tick 102; client_commit "$WORK/b3" "carole: policy v4" "Carole Petit" >/dev/null
run git -C "$WORK/b3" push origin HEAD:refs/heads/main
must "(b) push pinned to H3, upstream moved to H4 (hidden commit): denied, upstream unchanged" "denied $H4" \
  "$([ "$RC" != 0 ] && echo denied || echo accepted) $(up_git git s18b rev-parse main)"

# --- (c) Unpinned (ordinary view).
setup_standard_upstream s18c
git clone -q "$(view_url s18c "$F")" "$WORK/c"
H2="$(advance s18c 20 rh/private/notes.md "Notes v2 MARQUEUR-H2-CACHE" "rh: private notes v2 (H2, hidden)")"
write "$WORK/c/rh/politique-rh.md" "Policy v2 by Carole"
reset_tick 100; client_commit "$WORK/c" "carole: policy v2" "Carole Petit" >/dev/null
run git -C "$WORK/c" push origin HEAD:main
obs "(c) upstream moved by a hidden commit: push from ordinary view" "accepted, stacked on hidden commit" \
  "$([ "$RC" = 0 ] && [ "$(up_git git s18c rev-parse main~1)" = "$H2" ] && echo "accepted, stacked on hidden commit" || echo "code $RC")"
must "(c) hidden commit remains upstream" "Notes v2 MARQUEUR-H2-CACHE" "$(up_git git s18c show main:rh/private/notes.md)"

git -C "$SEED_DIR" pull -q "$UPSTREAM/git/s18c.git" main
H3="$(advance s18c 30 dev/choix-tech.md "Upstream ADR v3" "dev: upstream v3 (H3, visible)")"
write "$WORK/c/rh/politique-rh.md" "Policy v3 by Carole"
reset_tick 101; client_commit "$WORK/c" "carole: policy v3" "Carole Petit" >/dev/null
run git -C "$WORK/c" push origin HEAD:main
obs "(c) upstream moved by a visible commit (different file)" "rejected by git client-side (fetch first)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'fetch first' && echo "rejected by git client-side (fetch first)" || echo "code $RC")"
git -C "$WORK/c" reset -q --hard HEAD~1
git -C "$WORK/c" pull -q --ff-only origin main
H4="$(advance s18c 40 dev/choix-tech.md "Upstream ADR v4" "dev: upstream v4 (H4, same file)")"
write "$WORK/c/dev/choix-tech.md" "ADR v4 by Carole"
reset_tick 102; client_commit "$WORK/c" "carole: ADR v4" "Carole Petit" >/dev/null
run git -C "$WORK/c" push origin HEAD:main
r1="$RC"
run git -C "$WORK/c" pull --no-rebase origin main
obs "(c) upstream moved by a commit touching the same file" "push rejected (fetch first), then client-side pull conflict" \
  "$([ "$r1" != 0 ] && echo "push rejected (fetch first)" || echo "push accepted"), $(printf '%s' "$OUT" | grep -q 'CONFLICT' && echo "then client-side pull conflict" || echo "pull without conflict")"
must "(c) upstream keeps H4 version of the file" "Upstream ADR v4" "$(up_git git s18c show main:dev/choix-tech.md)"
git -C "$WORK/c" merge --abort 2>/dev/null

# --- (d) Push options: -o force rewrites upstream history.
setup_standard_upstream s18d
git clone -q "$(pin_url s18d "$C8")" "$WORK/d"
H2="$(advance s18d 20 rh/private/notes.md "Notes v2 MARQUEUR-H2-CACHE" "rh: private notes v2 (H2, hidden)")"
write "$WORK/d/dev/choix-tech.md" "Forced ADR"
reset_tick 100; client_commit "$WORK/d" "mallory: forced" "Mallory" >/dev/null
run git -C "$WORK/d" push origin HEAD:refs/heads/main
must "(d) without option: pinned push denied (upstream moved)" "denied" "$([ "$RC" != 0 ] && echo denied || echo accepted)"
run git -C "$WORK/d" push -o force origin HEAD:refs/heads/main
obs "(d) FLAW: same push with -o force" "accepted as forced update: H2 (hidden) erased from main history" \
  "$([ "$RC" = 0 ] && printf '%s' "$OUT" | grep -q 'forced update' && echo "accepted as forced update" || echo "denied (code $RC)"): $(
     up_git git s18d merge-base --is-ancestor "$H2" main && echo "H2 preserved" || echo "H2 (hidden) erased from main history")"
say "evidence: $(grep1 'forced update')"

setup_standard_upstream s18e
git clone -q "$(view_url s18e "$F")" "$WORK/e"
orphan="$(git -C "$WORK/e" commit-tree -m "mallory: orphan" "HEAD^{tree}")"
run git -C "$WORK/e" push -f origin "$orphan:refs/heads/main"
obs "(e) parentless commit, git push -f alone" "denied" "$([ "$RC" != 0 ] && echo denied || echo accepted)"
run git -C "$WORK/e" push -f -o force origin "$orphan:refs/heads/main"
obs "(e) FLAW: parentless commit with -o force: hidden content rh/private/ erased upstream" \
  "accepted: history replaced, rh/private/notes.md deleted" \
  "$([ "$RC" = 0 ] && echo accepted || echo "denied (code $RC)"): $(
     [ "$(up_git git s18e rev-list --count main)" = 1 ] && echo -n "history replaced, " || echo -n "history preserved, "
     up_git git s18e cat-file -e main:rh/private/notes.md 2>/dev/null && echo "rh/private/notes.md present" || echo "rh/private/notes.md deleted")"
# Options read by josh (josh-proxy code, PushOptions): merge, allow_orphans, edit,
# create, force, base, author. None checks upstream HEAD against an expected value.
obs "(e) josh advertises push options to every client (receive.advertisePushOptions)" "true" \
  "$("${COMPOSE[@]}" exec -T -u git josh git -C /data/git/overlay config receive.advertisePushOptions 2>&1)"
finish
