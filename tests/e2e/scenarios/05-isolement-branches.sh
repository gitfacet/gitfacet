#!/usr/bin/env bash
# josh injoignable depuis le poste ; filtre forgé ; branches et étiquettes annoncées.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 05 "DOIT TENIR + OBS" "josh non publié, filtre forgé refusé ; toutes les branches et étiquettes servies (filtrées)"
env_ensure
reset_depot
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

published() { "${COMPOSE[@]}" port "$1" "$2" 2>/dev/null | grep -E ':[1-9][0-9]*$' || true; }
must "josh-proxy : aucun port publié sur le poste" "" "$(published josh 8000)"
must "amont : aucun port publié sur le poste" "" "$(published upstream 80)"
must "ports publiés par le projet : passerelles seulement" "passerelle passerelle-vanilla" \
  "$(docker ps --filter "label=com.docker.compose.project=$PROJECT" --format '{{.Label "com.docker.compose.service"}} {{.Ports}}' | grep -- '->' | awk '{print $1}' | sort | tr '\n' ' ' | sed 's/ $//')"
must "filtre forgé dans l'adresse (…depot.git:/.git) → 404" 404 \
  "$(code -u alice:x "$GATEWAY/private/depot.git:/.git/info/refs?service=git-upload-pack")"
must "autre dépôt de l'amont → 404" 404 "$(code -u etienne:x "$GATEWAY/private/autre.git/info/refs?service=git-upload-pack")"
must "Git LFS → 404" 404 "$(code -u alice:x "$GATEWAY/private/depot.git/info/lfs/objects/batch")"

# Branche et étiquette dans l'amont, la branche modifie le dossier caché à alice.
git -C "$SEED_DIR" checkout -q -b brouillon
write "$SEED_DIR/rh/direction/grille.md" "Grille brouillon MARQUEUR-SECRET-BRANCHE"
write "$SEED_DIR/dev/brouillon.md" "brouillon visible MARQUEUR-DEV-BRANCHE"
reset_tick 50; det_commit "$SEED_DIR" "brouillon: grille MSG-CACHE-BRANCHE" "Carole Petit" >/dev/null
up_push "$SEED_DIR" brouillon refs/heads/brouillon
git -C "$SEED_DIR" checkout -q main
git -C "$SEED_DIR" tag v1 "$C2"; up_push "$SEED_DIR" v1 refs/tags/v1

refs="$(git ls-remote "$(gw_url alice)" | awk '{print $2}' | tr '\n' ' ' | sed 's/ $//')"
ecart "seules HEAD et refs/heads/main sont annoncées (design.md §3, D20)" "HEAD refs/heads/main" "$refs"
run git clone -q --mirror "$(gw_url alice)" "$WORK/mirror"
must "alice : clone miroir (toutes les références) réussi" 0 "$RC"
must "alice : rien du dossier caché, même dans la branche" "" \
  "$(list_markers "$WORK/mirror" 'MARQUEUR-SECRET|MSG-CACHE-GRILLE')"
obs "alice : la branche est servie filtrée (contenu visible de la branche reçu)" "MARQUEUR-DEV-BRANCHE" \
  "$(list_markers "$WORK/mirror" 'MARQUEUR-DEV-BRANCHE' | sed 's/ $//')"
obs "alice : message du commit de branche qui touchait aussi un chemin visible" "visible : MSG-CACHE-BRANCHE" \
  "$(n=$(list_markers "$WORK/mirror" 'MSG-CACHE-BRANCHE'); [ -n "$n" ] && echo "visible : ${n% }" || echo absent)"
finish
