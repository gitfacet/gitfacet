#!/usr/bin/env bash
# Jeton de service : une passerelle devant josh-proxy impose ses identifiants vers l'amont.
. "$(dirname "$0")/../lib/common.sh"
scenario 10 "DOIT TENIR + OBS" "Une passerelle authentifie, impose le filtre et remplace les identifiants par le jeton de service de l'amont"
env_ensure
# Amont protégé par mot de passe (compte svc). Passerelle : gateway/nginx.conf.
setup_standard_upstream s10 private
say "amont : /private/s10.git (mot de passe svc) ; passerelle : alice → ::dev/, bob → ::rh/"

gw() { echo "http://$1@127.0.0.1:${GW_PORT}/brain.git"; }

run git clone -q "$(gw alice:mdp-alice)" "$WORK/alice"
must "alice clone via la passerelle" 0 "$RC"
must "alice voit exactement sa vue (dev/)" "dev/choix-tech.md" \
  "$(git -C "$WORK/alice" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//')"
run git clone -q "$(gw bob:mdp-bob)" "$WORK/bob"
must "bob voit exactement sa vue (rh/)" "rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md" \
  "$(git -C "$WORK/bob" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//')"

run git clone -q "$(gw alice:mauvais)" "$WORK/x1"
must "mauvais mot de passe : refus" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
run git clone -q "$(gw mallory:mdp-mallory)" "$WORK/x2"
must "utilisateur authentifié sans filtre attribué : refus" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
run git clone -q "http://alice:mdp-alice@127.0.0.1:${GW_PORT}/brain.git:/.git" "$WORK/x3"
must "alice tente de choisir son filtre dans l'URL (:/ = tout) : refus" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"

# Push d'alice : josh relaie l'en-tête posé par la passerelle (jeton de service) vers l'amont.
write "$WORK/alice/dev/note.md" "Note d'alice"
reset_tick 100; client_commit "$WORK/alice" "alice: note" "Alice Martin" >/dev/null
run git -C "$WORK/alice" push origin HEAD:main
must "push d'alice via la passerelle accepté" 0 "$RC"
must "le commit d'alice est dans l'amont" "alice: note" "$(up_git private s10 log -1 --format=%s main)"
# git http-backend inscrit l'utilisateur HTTP authentifié (REMOTE_USER) dans le journal des références.
must "l'amont a reçu le push sous l'identité du compte de service" "svc" \
  "$(up_git private s10 reflog -1 --format=%gn main)"

# Sans passerelle : le client n'a pas le jeton de l'amont.
run git clone -q "$(view_url s10 '::dev/' private)" "$WORK/x4"
must "josh-proxy en direct sans identifiant : refus (josh relaie l'absence d'identifiant)" "refus" \
  "$([ "$RC" != 0 ] && echo refus || echo accepté)"
run git clone -q "http://alice:mdp-alice@127.0.0.1:${JOSH_PORT}/private/s10.git::dev/.git" "$WORK/x5"
must "josh-proxy en direct avec le mot de passe passerelle d'alice : refus par l'amont" "refus" \
  "$([ "$RC" != 0 ] && echo refus || echo accepté)"
obs "réponse vue par le client quand l'amont refuse ses identifiants" "Authentication failed" \
  "$(printf '%s' "$OUT" | grep -oE 'Authentication failed|error: [0-9]+' | head -1)"
finish
