#!/usr/bin/env bash
# Octroi puis restriction par un commit dans l'amont : délai d'application, historique
# antérieur à l'octroi, comportement d'un clone existant.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 04 "DOIT TENIR + OBS" "Octroi puis restriction : appliqués après le délai du cache (5 s) ; historique antérieur à l'octroi visible ; clone existant réécrit"
env_ensure
reset_depot
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"

run git clone -q "$(gw_url claire)" "$WORK/old"; must "claire clone avant l'octroi" 0 "$RC"
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
must "avant l'octroi : rh/direction/ absent" "" "$(list_markers "$WORK/old" 'MARQUEUR-SECRET-GRILLE')"

# --- Octroi : claire ajoutée dans rh/direction/.permissions (commit G).
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n  "claire": read\n# MARQUEUR-DIRECTION-PERMS'
G="$(advance 20 "direction: lecture pour claire" "Carole Petit")"
run git clone -q "$(gw_url claire)" "$WORK/tot"
obs "clone de claire aussitôt après l'octroi (règles en cache < 5 s)" "ancienne vue : rh/direction/ absent" \
  "$([ -e "$WORK/tot/rh/direction/grille.md" ] && echo "nouvelle vue" || echo "ancienne vue : rh/direction/ absent")"
sleep $((TTL + 1))
run git clone -q "$(gw_url claire)" "$WORK/new"
must "après le délai du cache : rh/direction/ visible pour claire" "Grille v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(cat "$WORK/new/rh/direction/grille.md" 2>&1)"
say "filtre de claire après l'octroi : $(last_filter claire)"
v1="$(list_markers "$WORK/new" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-GRILLE-V2')"
obs "historique de rh/direction/ antérieur à l'octroi (plan §4 : comportement history_on_grant: full)" \
  "visible : MARQUEUR-SECRET-GRILLE-V1 MSG-CACHE-GRILLE-V2" "visible : ${v1% }"
ecart "rien d'antérieur à l'octroi n'est montré (vue-filtree, règle de visibilité ; design.md §7)" \
  "versions antérieures à G absentes" "versions antérieures à G présentes (${v1% })"

run git -C "$WORK/old" fetch origin
obs "clone existant : git fetch" "mise à jour forcée" "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "mise à jour forcée" || echo "autre : $(grep1 'main')")"
run git -C "$WORK/old" merge --ff-only origin/main
obs "clone existant après l'octroi : avance rapide (git pull --ff-only)" "refusé : historique réécrit (pas d'avance rapide)" \
  "$([ "$RC" = 0 ] && echo "avance rapide" || echo "refusé : historique réécrit (pas d'avance rapide)")"
must "clone existant : l'ancienne tête n'est plus ancêtre de la nouvelle" "non" \
  "$(git -C "$WORK/old" merge-base --is-ancestor "$old_head" origin/main && echo oui || echo non)"

# --- Restriction : claire retirée (commit R).
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-DIRECTION-PERMS'
R="$(advance 30 "direction: claire retirée" "Carole Petit")"
sleep $((TTL + 1))
run git clone -q "$(gw_url claire)" "$WORK/after"
must "après la restriction et le délai : clone neuf sans rh/direction/ (présent ni passé)" "" \
  "$(list_markers "$WORK/after" 'MARQUEUR-SECRET-GRILLE|MSG-CACHE-GRILLE-V2|lecture pour claire')"
run git -C "$WORK/new" fetch origin
obs "clone fait pendant l'octroi : git fetch après la restriction" "mise à jour forcée" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "mise à jour forcée" || echo "autre ($RC)")"
obs "ce clone garde sur disque le contenu retiré (aucun effacement)" "présent" \
  "$(git -C "$WORK/new" cat-file -e "$(up_git rev-parse "$G:rh/direction/grille.md")" 2>/dev/null && echo présent || echo absent)"
finish
