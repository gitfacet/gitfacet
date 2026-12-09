#!/usr/bin/env bash
# Identité (fournisseur oidc, émetteur simulé idp) : le mot de passe HTTP Basic est un jeton
# d'identité, vérifié par la passerelle ; le nom d'utilisateur est ignoré. Sans jeton valide,
# jamais la vue de quelqu'un ; fournisseur injoignable → 503, jamais 401 (git effacerait un
# jeton valide).
. "$(dirname "$0")/../lib/e2e.sh"
scenario 02 "DOIT TENIR + OBS" "Identité oidc : jeton absent, faux, non signé, HMAC, d'une autre clé, expiré, d'un autre destinataire, émetteur ou domaine → 401 ; valide → sa vue ; fournisseur arrêté → 503"
env_ensure
reset_depot
P="/private/depot.git/info/refs?service=git-upload-pack"
U="$GATEWAY$P"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
# Code et présence de l'en-tête qui fait redemander ses identifiants à git.
code_hdr() {
  curl -s -D - -o /dev/null "$@" | awk 'NR == 1 { c = $2 } tolower($1) == "www-authenticate:" { h = " +WWW-Authenticate" } END { print c h }'
}
# Vue obtenue par un clone : « refus », ou quelques marqueurs.
view_of() { # view_of <dossier>
  [ -d "$1/.git" ] || { echo "refus"; return; }
  local v=""
  [ -f "$1/rh/politique-rh.md" ] && v="$v rh"
  [ -f "$1/rh/direction/grille.md" ] && v="$v direction"
  [ -f "$1/dev/choix-tech.md" ] && v="$v dev"
  echo "vue :${v}"
}
# Jeton signé RS256 par la clé A pour etienne (super-admin), avec des champs remplacés.
etienne_with() { jwt_rs256 A "$(claims_person etienne "$1")"; }

wait_ready "$GATEWAY" || "${COMPOSE[@]}" logs --tail 30 passerelle idp >&2
must "passerelle prête (émetteur découvert)" 200 "$(code "$GATEWAY/ready")"
NOW=$(date +%s)
T_ALICE="$(token_for alice)"
T_ETIENNE="$(token_for etienne)"

must "témoin : jeton valide d'etienne → 200 (les refus suivants ne viennent pas du banc)" 200 "$(code -u "x:$T_ETIENNE" "$U")"
# Aucun de ces jetons ne doit donner une vue : chacun prétend être etienne (super-admin).
must "sans jeton → 401 + WWW-Authenticate" "401 +WWW-Authenticate" "$(code_hdr "$U")"
run git clone -q "http://127.0.0.1:${GW_PORT}/private/depot.git" "$WORK/anon"
must "git clone sans identifiant → refus" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
must "mot de passe vide (« etienne: ») → 401" 401 "$(code -u 'etienne:' "$U")"
must "jeton faux : nom d'utilisateur etienne, mot de passe quelconque → 401" 401 "$(code -u 'etienne:nimporte' "$U")"
must "jeton faux : mot de passe « etienne » (ancien mode dev) → 401" 401 "$(code -u 'x:etienne' "$U")"
must "jeton faux : jeton d'accès Google (ya29.…) → 401" 401 "$(code -u 'x:ya29.a0AfH6SMBxyz' "$U")"
must "algorithme none (jeton sans signature) → 401" 401 "$(code -u "x:$(jwt_none "$(claims_person etienne)")" "$U")"
openssl rsa -in "$IDP_DIR/keys/A.pem" -pubout -out "$WORK/A.pub" 2>/dev/null
must "confusion d'algorithme : HMAC avec la clé publique comme secret → 401" 401 \
  "$(code -u "x:$(jwt_hs256 "$WORK/A.pub" "$(claims_person etienne)" A)" "$U")"
must "signé par une autre clé sous l'identifiant de la clé publiée → 401" 401 \
  "$(code -u "x:$(jwt_rs256 C "$(claims_person etienne)" A)" "$U")"
forged="$(printf '%s' "$T_ALICE" | cut -d. -f1).$(claims_person etienne | b64url).$(printf '%s' "$T_ALICE" | cut -d. -f3)"
must "émis pour quelqu'un d'autre : jeton d'alice dont l'email est remplacé par etienne → 401" 401 "$(code -u "x:$forged" "$U")"
must "expiré (obtenu il y a 1 h 05) → 401" 401 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' $((NOW - 3900)) $((NOW - 300)))")" "$U")"
must "durée de vie de 24 h (86 400 s, Clerk) → 200" 200 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' "$NOW" $((NOW + 86400)))")" "$U")"
must "durée de vie > 24 h (86 401 s) → 401" 401 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' "$NOW" $((NOW + 86401)))")" "$U")"
must "durée de vie de 30 jours → 401" 401 "$(code -u "x:$(etienne_with "$(printf '{"exp":%s}' $((NOW + 2592000)))")" "$U")"
must "émis dans le futur (iat dans 10 min) → 401" 401 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' $((NOW + 600)) $((NOW + 1200)))")" "$U")"
must "mauvais destinataire (aud d'une autre application) → 401" 401 "$(code -u "x:$(etienne_with '{"aud":"autre-appli"}')" "$U")"
must "plusieurs destinataires (aud = [gitacl-web, autre]) → 401" 401 "$(code -u "x:$(etienne_with '{"aud":["gitacl-web","autre-appli"]}')" "$U")"
must "mauvais émetteur (iss) → 401" 401 "$(code -u "x:$(etienne_with '{"iss":"https://evil.example"}')" "$U")"
must "email non vérifié → 401" 401 "$(code -u "x:$(etienne_with '{"email_verified":false}')" "$U")"
must "sans email → 401" 401 "$(code -u "x:$(jwt_rs256 A "$(claims_person etienne | jq -c 'del(.email)')")" "$U")"
must "mauvais domaine : email et hd d'une autre organisation → 401" 401 \
  "$(code -u "x:$(etienne_with '{"hd":"evil.test","email":"etienne@evil.test"}')" "$U")"
must "mauvais domaine : email hors domaine, hd du domaine → 401" 401 "$(code -u "x:$(etienne_with '{"email":"etienne@evil.test"}')" "$U")"
must "mauvais domaine : email du domaine, hd d'une autre organisation → 401" 401 "$(code -u "x:$(etienne_with '{"hd":"evil.test"}')" "$U")"
must "mauvais domaine : sous-domaine (etienne@x.acme.test) → 401" 401 "$(code -u "x:$(etienne_with '{"email":"etienne@x.acme.test"}')" "$U")"

# Jeton valide : la vue de son porteur, jamais celle du nom d'utilisateur.
run git clone -q "$(gw_url alice etienne)" "$WORK/o-alice"
must "jeton valide d'alice, nom d'utilisateur etienne → vue d'alice" "vue : rh dev" "$(view_of "$WORK/o-alice")"
run git clone -q "$(gw_url etienne)" "$WORK/o-etienne"
must "jeton valide d'etienne → vue du super-admin" "vue : rh direction dev" "$(view_of "$WORK/o-etienne")"
must "email en majuscules (Bob@acme.test) → identité bob" "vue : dev" \
  "$(git clone -q "http://x:$(jwt_rs256 A "$(claims_person x '{"email":"Bob@acme.test"}')")@127.0.0.1:${GW_PORT}/private/depot.git" "$WORK/o-bob" 2>/dev/null; view_of "$WORK/o-bob")"
must "identité inconnue (mallory, citée nulle part) → 403" 403 "$(code -u "$(basic_as mallory)" "$U")"
must "le jeton n'apparaît jamais dans le journal" 0 \
  "$(gw_logs | grep -cF "$(printf '%s' "$T_ALICE" | cut -d. -f3)" || true)"

# Clé inconnue, puis rotation : l'émetteur publie B. Un jeton à clé inconnue (C, jamais
# publiée) vient d'être refusé ; la vraie rotation suit de peu.
# Clé inconnue moins de 30 s après le dernier chargement des clés : la passerelle ne peut pas
# trancher et répond 503 (sans WWW-Authenticate) au lieu de 401 (4f54290) ; jamais d'accès.
kid_c="$(code -u "x:$(jwt_rs256 C "$(claims_person etienne)")" "$U")"
[ "$kid_c" = 401 ] || [ "$kid_c" = 503 ] && kid_c=refusé
must "signé par une clé non publiée (kid C) → refusé (401, ou 503 pendant le délai de rechargement)" "refusé" "$kid_c"
idp_publish A B
sleep 2
T_BOB_B="$(jwt_rs256 B "$(claims_person bob)")"
rot="$(code_hdr -u "x:$T_BOB_B" "$U")"
ecart "rotation (2 s après une clé inconnue) : jeton signé par la nouvelle clé B → jamais 401 (identite : 503 si les clés ne peuvent être rechargées)" "200 ou 503" "$rot"

# Fournisseur arrêté : clés en mémoire toujours acceptées ; clé inconnue → 503, jamais 401.
"${COMPOSE[@]}" stop -t 1 idp >/dev/null 2>&1
sleep 2
T_ALICE_C="$(jwt_rs256 C "$(claims_person alice)")"
ecart "fournisseur arrêté : jeton à clé inconnue → 503 sans WWW-Authenticate (identite)" "503" "$(code_hdr -u "x:$T_ALICE_C" "$U")"
run git clone -q "http://x:$T_ALICE_C@127.0.0.1:${GW_PORT}/private/depot.git" "$WORK/o-down"
ecart "fournisseur arrêté : git affiche une erreur serveur, pas « Authentication failed » (identite)" "503 sans échec d'authentification" \
  "$(printf '%s' "$OUT" | grep -q 'Authentication failed' && echo "échec d'authentification" || { printf '%s' "$OUT" | grep -q 503 && echo "503 sans échec d'authentification" || echo "autre : $OUT"; })"
must "fournisseur arrêté : jeton d'alice à clé déjà en mémoire → accepté" 200 "$(code -u "x:$T_ALICE" "$U")"
must "fournisseur arrêté : jeton faux toujours refusé (401)" 401 "$(code -u "x:${T_ALICE}x" "$U")"

# Démarrage pendant la panne : processus en vie, jeton bien formé → 503 ; prêt sans
# redémarrage dès que le fournisseur répond.
gateway_restart
U="$GATEWAY$P"
sleep 2
must "démarrage pendant la panne : passerelle en vie" "running" \
  "$(docker inspect -f '{{.State.Status}}' "$("${COMPOSE[@]}" ps -aq passerelle)" 2>/dev/null)"
ecart "démarrage pendant la panne : /ready → 503 (identite)" 503 "$(code "$GATEWAY/ready")"
must "démarrage pendant la panne : jeton valide → 503 sans WWW-Authenticate" "503" "$(code_hdr -u "x:$T_ALICE" "$U")"
must "démarrage pendant la panne : mot de passe « etienne » → 401" 401 "$(code -u 'x:etienne' "$U")"
"${COMPOSE[@]}" start idp >/dev/null 2>&1
wait_ready "$GATEWAY" 60
must "fournisseur revenu → /ready 200 sans redémarrage" 200 "$(code "$GATEWAY/ready")"
must "fournisseur revenu → jeton valide accepté" 200 "$(code -u "x:$T_ALICE" "$U")"

# Écarts restants entre le format de droits lu par server/ et la spécification.
# @all intégré (D6) : en place, vérifié par le banc core (tests/e2e/run-core.sh, zoe) ; ce jeu
# ouvre la racine au groupe déclaré @employes, d'où le 403 de mallory plus haut.
ecart "agent déclaré, désigné par son email de compte de service → identité agent (identite)" \
  "brain-reader@acme-ci.iam.gserviceaccount.com → agent-brain" \
  "$(code -u "x:$(jwt_rs256 A "$(claims_person x '{"email":"brain-reader@acme-ci.iam.gserviceaccount.com"}' | jq -c 'del(.hd)')")" "$U") (aucune notion d'agent dans la brique d'identité)"
finish
