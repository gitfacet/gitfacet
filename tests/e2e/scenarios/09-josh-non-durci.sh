#!/usr/bin/env bash
# La même passerelle devant josh-proxy tel que livré (sans les réglages qui interdisent de
# demander un objet par son identifiant), comme le lance server/README.md.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 09 "OBSERVATION" "Passerelle devant josh-proxy non durci : un objet caché demandé par son identifiant est-il servi ?"
env_ensure
reset_depot
sleep $((TTL + 1))   # la passerelle de comparaison relit les règles du jeu neuf
SECRET="$(up_git rev-parse main:rh/direction/grille.md)"

run git clone -q "$(gwv_url alice)" "$WORK/v"
obs "alice clone par la passerelle de comparaison : vue identique (rh/direction/ absent)" "" \
  "$(list_markers "$WORK/v" 'MARQUEUR-SECRET-GRILLE')"
run git -C "$WORK/v" fetch -q origin "$SECRET"
got="$(git -C "$WORK/v" cat-file -p "$SECRET" 2>/dev/null)"
obs "alice demande le blob caché par son identifiant (josh non durci)" "obtenu : Grille v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$([ -n "$got" ] && echo "obtenu : $got" || echo refusé)"
say "preuve : git fetch origin $SECRET → code $RC"
run git -C "$WORK/v" fetch -q origin "$C4"
obs "alice demande le commit amont C4 (direction: grille v2) par son identifiant" "obtenu" \
  "$(git -C "$WORK/v" cat-file -e "$C4" 2>/dev/null && echo "obtenu" || echo refusé)"
ecart "josh-proxy durci par la passerelle livrée (design.md §3, image-deployable « josh-proxy durci »)" \
  "objet caché refusé par identifiant" \
  "server/README.md lance josh-proxy sans les trois réglages uploadpack.* : objet caché servi"
finish
