#!/usr/bin/env bash
# Octroi puis restriction par un commit dans l'amont : délai d'application, coupure dans le
# temps (rien d'antérieur à l'octroi), comportement d'un clone existant.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 04 "DOIT TENIR" "Octroi puis restriction : appliqués dès la requête suivante ; rien d'antérieur à l'octroi ; clone existant mis à jour par avance rapide après l'octroi"
env_ensure
reset_depot
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"

run git clone -q "$(gw_url claire)" "$WORK/old"; must "claire clone avant l'octroi" 0 "$RC"
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
must "avant l'octroi : rh/direction/ absent" "" "$(list_markers "$WORK/old" 'MARQUEUR-SECRET-GRILLE')"

# --- Octroi : claire ajoutée dans rh/direction/.permissions (commit G).
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n  "claire": read\n# MARQUEUR-DIRECTION-PERMS'
G="$(advance 20 "direction: lecture pour claire" "Carole Petit")"
run git clone -q "$(gw_url claire)" "$WORK/new"
must "clone de claire aussitôt après l'octroi (règles lues au commit servi) : rh/direction/ visible" "Grille v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(cat "$WORK/new/rh/direction/grille.md" 2>&1)"
say "filtre de claire après l'octroi : $(last_filter claire)"
v1="$(list_markers "$WORK/new" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-GRILLE-V2')"
must "rien d'antérieur à l'octroi (design.md §7) : grille v1 et message de la grille v2 absents" "" "$v1"

run git -C "$WORK/old" fetch origin
must "clone existant : git fetch sans mise à jour forcée" "non" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo oui || echo non)"
run git -C "$WORK/old" merge --ff-only origin/main
must "clone existant après l'octroi : avance rapide (git pull --ff-only)" 0 "$RC"
must "clone existant : l'ancienne tête reste ancêtre de la nouvelle" "oui" \
  "$(git -C "$WORK/old" merge-base --is-ancestor "$old_head" origin/main && echo oui || echo non)"

# --- Restriction : claire retirée (commit R).
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-DIRECTION-PERMS'
R="$(advance 30 "direction: claire retirée" "Carole Petit")"
run git clone -q "$(gw_url claire)" "$WORK/after"
must "aussitôt après la restriction : clone neuf sans rh/direction/ (présent ni passé)" "" \
  "$(list_markers "$WORK/after" 'MARQUEUR-SECRET-GRILLE|MSG-CACHE-GRILLE-V2|lecture pour claire')"
run git -C "$WORK/new" fetch origin
must "clone fait pendant l'octroi : git fetch après la restriction" "mise à jour forcée" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "mise à jour forcée" || echo "autre ($RC)")"
must "ce clone garde sur disque le contenu retiré (aucun effacement)" "présent" \
  "$(git -C "$WORK/new" cat-file -e "$(up_git rev-parse "$G:rh/direction/grille.md")" 2>/dev/null && echo présent || echo absent)"
finish
