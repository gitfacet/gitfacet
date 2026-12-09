#!/usr/bin/env bash
# josh injoignable depuis le poste ; filtre forgé ; seule main est annoncée et servie.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 05 "DOIT TENIR" "josh non publié, filtre ou commit forgé refusé ; seule main est annoncée (HEAD → main), aucune autre branche ni étiquette servie"
env_ensure
reset_depot
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

published() { "${COMPOSE[@]}" port "$1" "$2" 2>/dev/null | grep -E ':[1-9][0-9]*$' || true; }
must "josh-proxy : aucun port publié sur le poste" "" "$(published josh 8000)"
must "amont : aucun port publié sur le poste" "" "$(published upstream 80)"
# La passerelle de comparaison (09) s'arrête d'elle-même devant josh non durci : on vérifie
# seulement qu'aucun autre service que les passerelles ne publie de port.
must "ports publiés par le projet : passerelles seulement" "" \
  "$(docker ps --filter "label=com.docker.compose.project=$PROJECT" --format '{{.Label "com.docker.compose.service"}} {{.Ports}}' | grep -- '->' | awk '{print $1}' | grep -vE '^passerelle(-vanilla)?$' || true)"
must "filtre forgé dans l'adresse (…depot.git:/.git) → 404" 404 \
  "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git:/.git/info/refs?service=git-upload-pack")"
must "commit forgé dans l'adresse (…depot.git@<commit>.git) → 404" 404 \
  "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git@$C4.git/info/refs?service=git-upload-pack")"
must "autre dépôt de l'amont → 404" 404 "$(code -u "$(basic_as etienne)" "$GATEWAY/private/autre.git/info/refs?service=git-upload-pack")"
must "Git LFS → 404" 404 "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git/info/lfs/objects/batch")"

# Branche et étiquette dans l'amont, la branche modifie le dossier caché à alice.
git -C "$SEED_DIR" checkout -q -b brouillon
write "$SEED_DIR/rh/direction/grille.md" "Grille brouillon MARQUEUR-SECRET-BRANCHE"
write "$SEED_DIR/dev/brouillon.md" "brouillon visible MARQUEUR-DEV-BRANCHE"
reset_tick 50; det_commit "$SEED_DIR" "brouillon: grille MSG-CACHE-BRANCHE" "Carole Petit" >/dev/null
up_push "$SEED_DIR" brouillon refs/heads/brouillon
git -C "$SEED_DIR" checkout -q main
git -C "$SEED_DIR" tag v1 "$C2"; up_push "$SEED_DIR" v1 refs/tags/v1

# Références annoncées, nom symbolique de HEAD compris, en protocole v2 (défaut) et v0.
annonce() { git -c protocol.version="$2" ls-remote --symref "$(gw_url "$1")" | awk '$1 == "ref:" { print $3 "->" $2; next } { print $2 }' | tr '\n' ' ' | sed 's/ $//'; }
for who in alice etienne; do for v in 2 0; do
  must "$who, protocole v$v : seules HEAD (→ main) et refs/heads/main annoncées (design.md §3, D20)" \
    "HEAD->refs/heads/main HEAD refs/heads/main" "$(annonce "$who" "$v")"
done; done
must "etienne (super-admin) : main annoncée sous son identifiant amont" "$(up_git rev-parse main)" \
  "$(git ls-remote "$(gw_url etienne)" refs/heads/main | cut -f1)"
run git clone -q --mirror "$(gw_url alice)" "$WORK/mirror"
must "alice : clone miroir réussi, une seule référence reçue" "0 refs/heads/main" \
  "$RC $(git -C "$WORK/mirror" for-each-ref --format='%(refname)' | tr '\n' ' ' | sed 's/ $//')"
must "alice : rien du dossier caché" "" "$(list_markers "$WORK/mirror" 'MARQUEUR-SECRET|MSG-CACHE-GRILLE')"
must "alice : rien de la branche brouillon (ni contenu visible, ni message)" "" \
  "$(list_markers "$WORK/mirror" 'MARQUEUR-DEV-BRANCHE|MSG-CACHE-BRANCHE')"
run git clone -q --mirror "$(gw_url etienne)" "$WORK/mirror-e"
must "etienne (super-admin) : ni la branche ni l'étiquette reçues" "refs/heads/main|" \
  "$(git -C "$WORK/mirror-e" for-each-ref --format='%(refname)' | tr '\n' ' ' | sed 's/ $//')|$(list_markers "$WORK/mirror-e" 'MARQUEUR-DEV-BRANCHE')"
run git -C "$WORK/mirror" fetch origin brouillon
must "alice : git fetch origin brouillon → refusé (référence inconnue)" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
say "preuve : $(grep1 "couldn't find|fatal")"
run git -C "$WORK/mirror" fetch origin "refs/tags/v1:refs/tags/v1"
must "alice : git fetch de l'étiquette v1 → refusé" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
BR="$(up_git rev-parse brouillon)"
run git -C "$WORK/mirror-e" fetch origin "$BR"
must "etienne : commit de la branche brouillon demandé par son identifiant → refusé" "refus absent" \
  "$([ "$RC" != 0 ] && echo refus || echo accepté) $(git -C "$WORK/mirror-e" cat-file -e "$BR" 2>/dev/null && echo présent || echo absent)"
finish
