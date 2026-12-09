#!/usr/bin/env bash
# git push par la passerelle : refusé (lecture seule dans cette version), amont inchangé.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 07 "DOIT TENIR" "git push par la passerelle refusé (403), y compris pour le super-admin ; amont inchangé"
env_ensure
reset_depot
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
head0="$(up_git rev-parse main)"

pousse() { # pousse <identité> <fichier>
  git clone -q "$(gw_url "$1")" "$WORK/p-$1"
  write "$WORK/p-$1/$2" "écrit par $1 MARQUEUR-PUSH"
  git -C "$WORK/p-$1" add -A && git -C "$WORK/p-$1" commit -qm "push de $1"
  run git -C "$WORK/p-$1" push origin main
  must "$1 : git push refusé" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
  say "preuve : $(grep1 '403|error|fatal')"
}
pousse alice dev/nouveau.md
pousse etienne rh/nouveau.md
must "receive-pack annoncé : 403" 403 "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git/info/refs?service=git-receive-pack")"
must "POST git-receive-pack : 403" 403 "$(code -u "$(basic_as etienne)" -X POST -H 'Content-Type: application/x-git-receive-pack-request' --data-binary '' "$GATEWAY/private/depot.git/git-receive-pack")"
must "amont inchangé" "$head0" "$(up_git rev-parse main)"
must "aucun contenu poussé dans l'amont" "0" "$(up_git log --all --format=%s | grep -c 'push de' || true)"
finish
