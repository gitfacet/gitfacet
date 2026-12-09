#!/usr/bin/env bash
# Identité : absente, vide, inconnue ; mot de passe ignoré ; agent non déclaré.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 02 "DOIT TENIR + OBS" "Identité absente ou vide refusée (401) ; identité inconnue sans droit (403) ; le mot de passe n'est pas lu"
env_ensure
reset_depot
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

must "sans en-tête d'authentification → 401" 401 "$(code "$U")"
must "nom d'utilisateur vide (« :alice ») → 401" 401 "$(code -u ':alice' "$U")"
must "nom invalide (« @rh ») → 401" 401 "$(code -u '@rh:x' "$U")"
run git clone -q "http://127.0.0.1:${GW_PORT}/private/depot.git" "$WORK/anon"
must "git clone sans identifiant → refus" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
must "identité inconnue (mallory, citée nulle part) → 403" 403 "$(code -u 'mallory:x' "$U")"

# Le mot de passe est ignoré : n'importe quel mot de passe donne la vue du nom d'utilisateur.
run git clone -q "$(gw_url alice "pas-le-sien")" "$WORK/a1"
obs "alice avec un mot de passe quelconque" "vue d'alice servie" \
  "$([ "$RC" = 0 ] && [ -f "$WORK/a1/rh/politique-rh.md" ] && echo "vue d'alice servie" || echo "refus ($RC)")"
run git clone -q "$(gw_url etienne "x")" "$WORK/usurp"
obs "n'importe qui se présente comme etienne (super-admin)" "vue complète servie" \
  "$([ "$RC" = 0 ] && [ -f "$WORK/usurp/rh/direction/grille.md" ] && echo "vue complète servie" || echo "refus ($RC)")"
ecart "fournisseur dev : le jeton présenté comme MOT DE PASSE est l'identifiant (identite, « Fournisseur dev »)" \
  "utilisateur « x », mot de passe « alice » → alice" "réponse $(code -u 'x:alice' "$U") (identité lue dans le nom d'utilisateur, « x »)"
ecart "@all intégré : toute personne reconnue lit ce que @all lit (D6)" "mallory lit la racine" \
  "403 : @all est le groupe .org/groups/all.yaml, mallory n'y est pas"
ecart "agent non déclaré dans .org/agents.yaml → 401 (identite)" "agent-inconnu → 401" \
  "$(code -u 'agent-inconnu:x' "$U") (aucune notion d'agent)"
ecart "majuscules refusées dans un identifiant (format-permissions)" "Alice refusé" \
  "Alice → $(code -u 'Alice:x' "$U") (nom accepté, distinct de alice, aucun droit)"
finish
