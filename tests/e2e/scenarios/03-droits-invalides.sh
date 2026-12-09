#!/usr/bin/env bash
# Fichier de droits invalide dans l'amont : que sert la passerelle ?
. "$(dirname "$0")/../lib/e2e.sh"
scenario 03 "DOIT TENIR + OBS" "Fichier de droits invalide : dernières règles valides gardées (pas de 503) ; 503 seulement sans aucune règle valide"
env_ensure
reset_depot
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
must "avant : claire lit rh/" 200 "$(code -u claire:x "$U")"

# Un seul commit : claire est retirée de rh/ (inherit: false sans elle) ET un autre fichier
# de droits devient invalide (clé inconnue).
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin'
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write\ndeny:\n  bob: read'
INV="$(advance 20 "rh: restreint ; dev: fichier invalide" "Etienne Durand")"
sleep $((TTL + 1))
run git clone -q "$(gw_url claire)" "$WORK/claire"
ecart "fichier de droits invalide à la tête → 503 pour tous (format-permissions)" "HTTP 503, rien servi" \
  "clone $([ "$RC" = 0 ] && echo réussi || echo "refusé ($RC)") avec les anciennes règles"
obs "la restriction du même commit n'est pas appliquée (anciennes règles gardées)" "claire lit encore rh/politique-rh.md" \
  "$([ -f "$WORK/claire/rh/politique-rh.md" ] && echo "claire lit encore rh/politique-rh.md" || echo "rh/ caché")"
say "journal : $(gw_logs | grep -m1 'règles non rafraîchies' | sed 's/.*ERROR//' | cut -c1-200)"

# Passerelle redémarrée à vide alors que la tête est invalide : aucune règle valide.
gateway_restart
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"   # nouveau port publié
for _ in $(seq 1 60); do [ "$(code "$GATEWAY/ready")" != 000 ] && break; sleep 0.5; done
must "passerelle neuve, tête invalide : 503 (« sans elles, 503 », server/README.md)" 503 "$(code -u claire:x "$U")"
must "passerelle neuve, tête invalide : 503 aussi pour le super-admin" 503 "$(code -u etienne:x "$U")"
obs "/ready quand aucune règle valide n'a pu être chargée" 503 "$(code "$GATEWAY/ready")"

# Correction dans l'amont : retour au service.
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write'
advance 21 "dev: fichier corrigé" "Etienne Durand" >/dev/null
must "après correction : claire servie, rh/ restreint appliqué" "200 absent" \
  "$(code -u claire:x "$U") $(git clone -q "$(gw_url claire)" "$WORK/c2" 2>/dev/null; [ -e "$WORK/c2/rh/politique-rh.md" ] && echo présent || echo absent)"
finish
