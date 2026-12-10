#!/usr/bin/env bash
# Branches and tags: what josh advertises and serves through a view besides main.
. "$(dirname "$0")/../lib/common.sh"
scenario 16 "MUST HOLD + OBS" "All branches and tags pass through a view; @refs/heads/main restricts reads, not writes"
env_ensure
josh_restart_clean   # headroom below 32-packfile limit (see scenario 19)
setup_standard_upstream s16

# Upstream: main = C8; branch brouillon branched from C5 with a file in hidden rh/direction/
# and a file in visible rh/; tags v1 (lightweight, on C3) and v2 (annotated, on C6).
git -C "$SEED_DIR" checkout -q -b brouillon "$C5"
reset_tick 30
write "$SEED_DIR/rh/direction/plan.md" "Draft plan MARQUEUR-BROUILLON-CACHE"
write "$SEED_DIR/rh/ancien.md" "Old text MARQUEUR-BROUILLON-AVANT-OCTROI"
det_commit "$SEED_DIR" "draft MSG-BROUILLON" "Diane Roux" >/dev/null
git -C "$SEED_DIR" checkout -q main
git -C "$SEED_DIR" tag v1 "$C3"
git -C "$SEED_DIR" tag -a -m "version 2 MSG-ETIQUETTE-ANNOTEE" v2 "$C6"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s16.git" main brouillon v1 v2

refs() { git ls-remote "$1" 2>&1 | awk '{print $2}' | tr '\n' ' ' | sed 's/ $//'; }
files() { git -C "$1" ls-tree -r --name-only "$2" 2>&1 | tr '\n' ' ' | sed 's/ $//'; }

# --- (a) Refs advertised by a view.
F=':exclude[::rh/direction/]'
V="$(view_url s16 "$F")"
say "(a) view: $F"
obs "(a) refs advertised by view" "HEAD refs/heads/brouillon refs/heads/main refs/tags/v1 refs/tags/v2" "$(refs "$V")"
obs "(a) annotated tag: josh advertises it as a lightweight tag (message dropped)" \
  "no v2^{}, message absent" \
  "$(git ls-remote "$V" | grep -q 'v2\^{}' && echo "v2^{} present" || echo "no v2^{}"), $(
     git clone -q "$V" "$WORK/a" && n=$(list_markers "$WORK/a" 'MSG-ETIQUETTE-ANNOTEE'); [ -n "$n" ] && echo "message present" || echo "message absent")"
obs "(a) ::dev/ view: a tag whose filtered view would be empty disappears (v1 on C3)" \
  "HEAD refs/heads/brouillon refs/heads/main refs/tags/v2" "$(refs "$(view_url s16 '::dev/')")"

# --- (b) The other branch clones through the view, filtered.
run git clone -q -b brouillon "$V" "$WORK/b"
must "(b) clone of brouillon branch through view" 0 "$RC"
must "(b) filter applies to brouillon: rh/direction/ absent (content, name)" " " \
  "$(list_markers "$WORK/b" 'MARQUEUR-BROUILLON-CACHE') $(all_tree_paths "$WORK/b" | grep -xE 'direction|plan.md' | tr '\n' ' ')"
obs "(b) files of brouillon in view" \
  ".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md rh/.permissions rh/ancien.md rh/grille-salaires.md rh/politique-rh.md" \
  "$(files "$WORK/b" HEAD)"

# --- (c) Time cutoff: a branch that is not an ancestor of G escapes "<G".
reset_tick 40
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read'
G="$(det_commit "$SEED_DIR" "grant: rh/ for carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s16.git" main
FT=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
say "(c) G = $G (brouillon was created before G); filter: $FT"
run git clone -q "$(view_url s16 "$FT")" "$WORK/c"
must "(c) main branch alone: zero rh/ content prior to G" "" \
  "$(git -C "$WORK/c" rev-list main | while read -r c; do git -C "$WORK/c" ls-tree -r "$c"; done | awk '{print $3}' | sort -u |
     while read -r b; do git -C "$WORK/c" cat-file -p "$b"; done | LC_ALL=C grep -aoE 'MARQUEUR-SECRET-GRILLE-V1' | sort -u)"
obs "(c) LEAK via brouillon branch: prior rh/ content served in full" \
  "leak: MARQUEUR-BROUILLON-AVANT-OCTROI MARQUEUR-BROUILLON-CACHE MARQUEUR-SECRET-GRILLE-V1 MSG-BROUILLON" \
  "$(n=$(list_markers "$WORK/c" 'MARQUEUR-BROUILLON-[A-Z-]+|MARQUEUR-SECRET-GRILLE-V1|MSG-BROUILLON'); [ -n "$n" ] && echo "leak: ${n% }" || echo "no leak")"
say "evidence: origin/brouillon in time-cut view = $(files "$WORK/c" origin/brouillon)"

# --- (d) Restrict view to a single branch: URL form <repo>.git@refs/heads/main<filter>.git
VM="$JOSH/git/s16.git@refs/heads/main$(enc_filter "$FT").git"
say "(d) URL: .../s16.git@refs/heads/main<filter>.git"
must "(d) @refs/heads/main: only HEAD and main are advertised" "HEAD refs/heads/main" "$(refs "$VM")"
run git clone -q "$VM" "$WORK/d"
must "(d) @refs/heads/main with time cutoff: zero leak prior to G" "" \
  "$(list_markers "$WORK/d" 'MARQUEUR-BROUILLON-[A-Z-]+|MARQUEUR-SECRET-GRILLE-V1|MSG-BROUILLON')"
BV="$(git ls-remote "$(view_url s16 "$FT")" refs/heads/brouillon | cut -f1)"
run git -C "$WORK/d" fetch origin "$BV"
must "(d) @refs/heads/main: requesting brouillon by view SHA denied (hardened josh)" "denied" \
  "$([ "$RC" != 0 ] && echo denied || echo obtained)"
say "evidence: $(grep1 'unadvertised|not our ref')"
obs "(d) no josh-proxy CLI option restricts served branches" \
  "options: --remote --local --poll --gc --require-auth --no-background --port --cache-duration --filter-prefix --http-retry" \
  "options: $("${COMPOSE[@]}" exec -T josh josh-proxy --help 2>/dev/null | grep -oE '^ +(-[a-z], )?--[a-z-]+' | grep -oE -- '--[a-z-]+' | grep -vE -- '--(help|version)' | tr '\n' ' ' | sed 's/ $//')"

# --- (e) Writing to a branch other than main.
before_main="$(up_git git s16 rev-parse main)"
write "$WORK/b/rh/ancien.md" "Edited by Bob on brouillon"
reset_tick 100; client_commit "$WORK/b" "bob: brouillon" "Bob Leroy" >/dev/null
run git -C "$WORK/b" push origin HEAD:brouillon
obs "(e) push to brouillon through view" "accepted, landed on upstream brouillon" \
  "$([ "$RC" = 0 ] && [ "$(up_git git s16 log -1 --format=%s brouillon)" = "bob: brouillon" ] && echo "accepted, landed on upstream brouillon" || echo "denied (code $RC)")"
must "(e) push to brouillon: main and hidden dir on brouillon intact upstream" \
  "$before_main Draft plan MARQUEUR-BROUILLON-CACHE" \
  "$(up_git git s16 rev-parse main) $(up_git git s16 show brouillon:rh/direction/plan.md 2>&1)"

write "$WORK/b/rh/ancien.md" "Edited by Bob via main-restricted URL"
reset_tick 101; client_commit "$WORK/b" "bob: via @main" "Bob Leroy" >/dev/null
run git -C "$WORK/b" push "$JOSH/git/s16.git@refs/heads/main$(enc_filter "$F").git" HEAD:refs/heads/brouillon
obs "(e) push to brouillon via @refs/heads/main URL" "accepted (URL does not restrict writes)" \
  "$([ "$RC" = 0 ] && [ "$(up_git git s16 log -1 --format=%s brouillon)" = "bob: via @main" ] && echo "accepted (URL does not restrict writes)" || echo "denied (code $RC)")"

run git -C "$WORK/b" push origin HEAD:refs/heads/nouvelle
obs "(e) branch creation without push option" "rejected: Reference does not exist on remote" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'does not exist on remote' && echo "rejected: Reference does not exist on remote" || echo "code $RC")"
run git -C "$WORK/b" push -o base=main origin HEAD:refs/heads/nouvelle
obs "(e) branch creation with -o base=main" "created upstream" \
  "$([ "$RC" = 0 ] && up_git git s16 rev-parse -q --verify refs/heads/nouvelle >/dev/null && echo "created upstream" || echo "rejected (code $RC)")"
git -C "$WORK/b" tag t-bob
run git -C "$WORK/b" push origin t-bob
obs "(e) tag push" "rejected (hook declined)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'hook declined' && echo "rejected (hook declined)" || echo "code $RC")"
finish
