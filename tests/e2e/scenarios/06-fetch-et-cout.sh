#!/usr/bin/env bash
# Un fetch sans changement ne télécharge rien ; coût du premier passage par la passerelle
# (petit dépôt et dépôt gonflé).
. "$(dirname "$0")/../lib/e2e.sh"
scenario 06 "DOIT TENIR + OBS" "Fetch sans changement : rien téléchargé (aussi après un commit caché) ; coût du premier passage mesuré"
env_ensure
reset_depot
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }
timed() { local t0; t0=$(now_ms); "$@" >/dev/null 2>&1; echo $(( $(now_ms) - t0 )); }
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"

run git clone -q "$(gw_url alice)" "$WORK/a"; must "alice : clone" 0 "$RC"
b0="$(pack_bytes "$WORK/a")"; o0="$(obj_count "$WORK/a")"
run git -C "$WORK/a" fetch origin
must "fetch aussitôt après le clone : sortie vide, aucun objet reçu" "|$o0|$b0" "$OUT|$(obj_count "$WORK/a")|$(pack_bytes "$WORK/a")"
run git -C "$WORK/a" -c protocol.version=0 fetch origin
must "second fetch, protocole v0 : rien reçu" "|$o0" "$OUT|$(obj_count "$WORK/a")"
write "$SEED_DIR/rh/direction/grille.md" "Grille v3 MARQUEUR-SECRET-GRILLE-V3"
advance 20 "direction: grille v3 MSG-CACHE-GRILLE-V3" "Carole Petit" >/dev/null
run git -C "$WORK/a" fetch origin
must "commit amont dans un dossier caché à alice : son fetch ne reçoit rien" "|$o0" "$OUT|$(obj_count "$WORK/a")"

# --- Coût du premier passage, petit dépôt (durées en millisecondes, indicatives).
gateway_restart; wait_gateway
# médiane <valeurs…>
mediane() { printf '%s\n' "$@" | sort -n | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}'; }
d_cold=$(timed git ls-remote "$(gw_url alice)")
w=(); for _ in 1 2 3 4 5 6 7; do w+=("$(timed git ls-remote "$(gw_url alice)")"); done
d_warm="$(mediane "${w[@]}")"
r=(); for i in 1 2 3 4 5; do
  write "$SEED_DIR/dev/mesure.md" "mesure $i"; advance $((60 + i)) "dev: mesure $i" "Bob Leroy" >/dev/null
  r+=("$(timed git ls-remote "$(gw_url alice)")")
done
d_reload="$(mediane "${r[@]}")"
say "petit dépôt, git ls-remote : premier après démarrage ${d_cold} ms ; même tête (règles en mémoire) médiane ${d_warm} ms (${w[*]}) ; nouvelle tête (règles relues au commit) médiane ${d_reload} ms (${r[*]})"
d_clone=$(timed git clone -q "$(gw_url bob)" "$WORK/b1")
d_clone2=$(timed git clone -q "$(gw_url bob)" "$WORK/b2")
say "petit dépôt, clone de bob : premier ${d_clone} ms ; second ${d_clone2} ms"

# --- Dépôt gonflé : 250 commits, environ 50 Mo, règles ajoutées au dernier commit.
new_depot
rm -rf "$WORK/bulk"; seed_bulk "$WORK/bulk"
cp -R "$SEED_DIR/.org" "$WORK/bulk/.org"; cp "$SEED_DIR/.permissions" "$WORK/bulk/.permissions"
write "$WORK/bulk/gros/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh": read'
reset_tick 900; det_commit "$WORK/bulk" "règles" "Etienne Durand" >/dev/null
up_push "$WORK/bulk"
gateway_restart; wait_gateway
d_bc=$(timed git clone -q "$(gw_url alice)" "$WORK/g1")
must "dépôt gonflé : alice ne reçoit pas gros/ (réservé à @rh)" "" "$(files_of "$WORK/g1" | tr ' ' '\n' | grep '^gros/' | grep -v '.permissions' | head -1)"
d_bc2=$(timed git clone -q "$(gw_url alice)" "$WORK/g2")
gb="$(pack_bytes "$WORK/g2")"
run git -C "$WORK/g2" fetch origin
must "dépôt gonflé : fetch sans changement ne reçoit rien" "|$gb" "$OUT|$(pack_bytes "$WORK/g2")"
d_e1=$(timed git clone -q "$(gw_url etienne)" "$WORK/e1")
say "dépôt gonflé : clone d'alice (vue sans gros/) premier ${d_bc} ms, second ${d_bc2} ms, $gb octets ; clone complet d'etienne ${d_e1} ms, $(pack_bytes "$WORK/e1") octets"
obs "surcoût de la passerelle par requête (règles en mémoire) inférieur à 200 ms" "oui" "$([ "$d_warm" -lt 200 ] && echo oui || echo "non (${d_warm} ms)")"
finish
