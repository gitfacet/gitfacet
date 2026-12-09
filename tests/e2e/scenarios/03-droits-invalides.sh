#!/usr/bin/env bash
# Fichier de droits invalide dans l'amont : la passerelle refuse tout (503), sans repli sur les
# règles d'un commit antérieur, puis reprend seule quand un commit corrige le fichier.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 03 "DOIT TENIR" "Fichier de droits invalide à la tête : 503 pour tous, /ready 503, motif journalisé ; reprise seule après correction"
env_ensure
reset_depot
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
must "avant : claire lit rh/" 200 "$(code -u "$(basic_as claire)" "$U")"

# Un seul commit : claire est retirée de rh/ (inherit: false sans elle) ET un autre fichier
# de droits devient invalide (clé inconnue).
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin'
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write\ndeny:\n  bob: read'
INV="$(advance 20 "rh: restreint ; dev: fichier invalide" "Etienne Durand")"
# Aussitôt, sans attente : la tête est lue à chaque requête.
run git clone -q "$(gw_url claire)" "$WORK/claire"
must "clone de claire aussitôt après le commit invalide : refusé" "refus" "$([ "$RC" != 0 ] && echo refus || echo réussi)"
must "rien reçu" "absent" "$([ -e "$WORK/claire/rh/politique-rh.md" ] && echo présent || echo absent)"
say "preuve : $(grep1 '503|error|fatal')"
must "info/refs : 503 pour claire" 503 "$(code -u "$(basic_as claire)" "$U")"
must "info/refs : 503 pour le super-admin" 503 "$(code -u "$(basic_as etienne)" "$U")"
must "info/refs : 503 pour une identité inconnue" 503 "$(code -u "$(basic_as mallory)" "$U")"
must "/ready : 503" 503 "$(code "$GATEWAY/ready")"
must "journal : motif clair (commit, fichier fautif)" "oui" \
  "$(gw_logs | grep 'fichiers de droits invalides au commit' | grep "$INV" | grep -q 'dev/.permissions' && echo oui || echo non)"
say "journal : $(gw_logs | grep -m1 'fichiers de droits invalides' | sed 's/.*ERROR//' | cut -c1-220)"

# Passerelle redémarrée à vide alors que la tête est invalide : même refus.
gateway_restart
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"   # nouveau port publié
for _ in $(seq 1 60); do [ "$(code "$GATEWAY/ready")" != 000 ] && break; sleep 0.5; done
must "passerelle neuve, tête invalide : 503 pour claire" 503 "$(code -u "$(basic_as claire)" "$U")"
must "passerelle neuve, tête invalide : 503 pour le super-admin" 503 "$(code -u "$(basic_as etienne)" "$U")"
must "passerelle neuve : /ready 503" 503 "$(code "$GATEWAY/ready")"

# Correction dans l'amont : retour au service, sans attente, avec la restriction du commit précédent.
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write'
advance 21 "dev: fichier corrigé" "Etienne Durand" >/dev/null
must "après correction : /ready 200" 200 "$(code "$GATEWAY/ready")"
must "après correction : claire servie, rh/ restreint appliqué" "200 absent" \
  "$(code -u "$(basic_as claire)" "$U") $(git clone -q "$(gw_url claire)" "$WORK/c2" 2>/dev/null; [ -e "$WORK/c2/rh/politique-rh.md" ] && echo présent || echo absent)"
finish
