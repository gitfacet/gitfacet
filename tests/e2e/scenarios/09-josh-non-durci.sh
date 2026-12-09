#!/usr/bin/env bash
# josh-proxy durci partout où son lancement est documenté dans server/ ; la passerelle refuse de
# démarrer devant un josh-proxy tel que livré (sans les réglages qui interdisent de demander un
# objet par son identifiant), donc aucun objet caché n'est servi par elle.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 09 "DOIT TENIR + OBS" "Mode d'emploi de server/ : josh durci ; passerelle devant josh non durci : refuse de démarrer, rien servi"
env_ensure
reset_depot
SERVER_DIR="$E2E_DIR/../../server"
SETTINGS="uploadpack.allowAnySHA1InWant uploadpack.allowReachableSHA1InWant uploadpack.allowTipSHA1InWant"

# --- (a) Chaque façon documentée de lancer josh dans server/ porte les trois réglages à false.
# Fichiers de lancement : le mode d'emploi, le test de bout en bout, et tout fichier de server/
# qui appelle josh-proxy (scripts, compose, Dockerfile) hors code Rust et dossier target/.
launchers="$(cd "$SERVER_DIR" && grep -rlE 'josh-proxy( |:)|joshproject/josh-proxy' --exclude-dir=target --exclude-dir=crates . | sort | tr '\n' ' ' | sed 's/ $//')"
say "fichiers de server/ qui lancent josh-proxy : $launchers"
inclut() {
  case " $launchers " in *" ./README.md "*) ;; *) echo "non ($launchers)"; return ;; esac
  case " $launchers " in *" ./tests/e2e.sh "*) echo oui ;; *) echo "non ($launchers)" ;; esac
}
must "le mode d'emploi et le test de bout en bout sont parmi eux" "oui" "$(inclut)"
manque=""
for f in $launchers; do
  for k in $SETTINGS; do
    # Le réglage et sa valeur false, écrits comme GIT_CONFIG_KEY_n=<réglage> … GIT_CONFIG_VALUE_n=false.
    n="$(grep -oE "GIT_CONFIG_KEY_[0-9]+=$k" "$SERVER_DIR/$f" | head -1 | sed -E 's/GIT_CONFIG_KEY_([0-9]+)=.*/\1/')"
    if [ -z "$n" ] || ! grep -qE "GIT_CONFIG_VALUE_$n=false" "$SERVER_DIR/$f"; then manque="$manque $f:$k"; fi
  done
  grep -qE 'GIT_CONFIG_COUNT=3' "$SERVER_DIR/$f" || manque="$manque $f:GIT_CONFIG_COUNT"
done
must "chaque lancement documenté met les trois réglages uploadpack.* à false" "" "${manque# }"

# --- (b) Même passerelle devant josh tel que livré (josh-vanilla, sans ces réglages).
"${COMPOSE[@]}" up -d passerelle-vanilla >/dev/null 2>&1
etat=""
for _ in $(seq 1 240); do  # jusqu'à 2 min : sous charge, josh-vanilla tarde à répondre à la sonde
  etat="$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$("${COMPOSE[@]}" ps -aq passerelle-vanilla)" 2>/dev/null)"
  [ "${etat%% *}" = exited ] && break; sleep 0.5
done
must "passerelle devant josh non durci : s'arrête d'elle-même (code 2)" "exited 2" "$etat"
must "son journal donne le motif" "oui" \
  "$("${COMPOSE[@]}" logs --no-color passerelle-vanilla 2>/dev/null | grep 'josh-proxy non durci' >/dev/null && echo oui || echo non)"
say "journal : $("${COMPOSE[@]}" logs --no-color --no-log-prefix passerelle-vanilla 2>/dev/null | grep -m1 'non durci' | sed 's/.*ERROR//' | cut -c1-220)"
resolve_ports
run git clone -q "$(gwv_url alice)" "$WORK/v"
must "alice : clone par la passerelle de comparaison impossible" "refus" "$([ "$RC" != 0 ] && echo refus || echo réussi)"
SECRET="$(up_git rev-parse main:rh/direction/grille.md)"
must "le blob caché n'a été reçu nulle part" "" "$(list_markers "$WORK/v" 'MARQUEUR-SECRET-GRILLE' 2>/dev/null)"

# --- (c) La passerelle principale (josh durci) refuse le même blob demandé par son identifiant.
run git clone -q "$(gw_url alice)" "$WORK/a"
run git -C "$WORK/a" fetch -q origin "$SECRET"
must "passerelle principale : blob caché demandé par identifiant → refusé" "refus absent" \
  "$([ "$RC" != 0 ] && echo refus || echo obtenu) $(git -C "$WORK/a" cat-file -e "$SECRET" 2>/dev/null && echo présent || echo absent)"
run git -C "$WORK/a" fetch -q origin "$C4"
must "passerelle principale : commit amont C4 demandé par identifiant → refusé" "absent" \
  "$(git -C "$WORK/a" cat-file -e "$C4" 2>/dev/null && echo présent || echo absent)"
obs "josh tel que livré annonce les capacités qui trahissent l'absence de durcissement" "allow-tip-sha1-in-want" \
  "$("${COMPOSE[@]}" logs --no-color passerelle-vanilla 2>/dev/null | grep -o 'annonce « [a-z0-9-]* »' | head -1 | sed 's/annonce « //; s/ »//')"
finish
